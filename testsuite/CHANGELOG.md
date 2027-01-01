# Changelog

Every notable change is documented here, newest first. The GitHub
Release objects are the canonical record — this file mirrors them
(rhoella/rhoella-testsuite).

## [v0.1.32](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.32) — 2027-01-02

Adjacent-use-case surfaces (rhoella/rhoella#495): `surfaces.json` grows from 182 to **193 rows** with the eleven new reference surfaces — `case_map`, `qa_catalog`, `diff_catalog`, `pseudo_localize`, `script_metadata`, `territory_info`, `primary_zone`, `calendar_data`, `code_mappings`, `language_group`, `language_groups` (the ruby column filled; the other leg columns follow in the next snapshot). `RUNTIME-CONTRACT.md` gains the case-mapping, catalog QA/diff and supplementary-register sections.

## [v0.1.31](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.31) — 2027-01-01

`RUNTIME-CONTRACT.md` gains the **Unicode normalization** section (rhoella/rhoella#490): the four predefined Fluent/transform ops NFC, NFD, NFKC and NFKD evaluate the baked UCD 18.0.0 tables on every Ractor (the canonical NFD decompositions and combining classes from the reference, the compatibility decompositions and composition exclusions from rhoella-cldr 0.2.57 `normalization.json`), and every leg replays the 1,259-case oracle `testsuite/fuzz/normalization-oracle.json` (`tools/normalization_oracle.rb`, sha256 `28d98401…`: curated UCD-18-new compatibility entries, composition exclusions, new combining classes, Hangul, singletons and a systematic UCD 18.0.0 NormalizationTest.txt slice). `surfaces.json` unchanged (182).

## [v0.1.30](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.30) — 2027-01-01

`RUNTIME-CONTRACT.md` segmentation section updated for rhoella-cldr 0.2.56 (rhoella/rhoella-cldr#186, rhoella/rhoella#481): the second Unicode 18.0.0 rule override — line rule 12.1 → `[^ $SP $HY $HH] × $GL` (UAX #14 rev 57 [187-C46], LB12a) — closes the last UCD line-break ruling: **all 22,655 UCD 18.0.0 break tests pass with 0 ruled** (grapheme 853/853, word 1,944/1,944, sentence 512/512, line 19,346/19,346). The 281-case oracle is unchanged (sha256 `6a5623…`); `surfaces.json` unchanged (182).

## [v0.1.29](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.29) — 2027-01-01

The core semantics vectors gain the selector-cycle cases (rhoella/rhoella#480, the fuzz find in rhoella-rs#145): `selector-cycle-self` → `Value`, `selector-cycle-indirect-a`/`b` → `Y` — a message reference inside a select selector or call argument that reaches itself on the stack falls back to `{id}` (never unbounded recursion). `core.json` now 119 vectors; `resources/core.ftl` carries the three messages. `RUNTIME-CONTRACT.md` and `surfaces.json` unchanged.

## [v0.1.28](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.28) — 2027-01-01

`RUNTIME-CONTRACT.md` transforms section updated for rhoella/rhoella#470: UnicodeSet string elements (`{abc}`), `Any-Title`/`Title` (ICU TitlecaseTransliterator semantics), `\xHH` escapes, quoted backslashes and the width inverse — **285 of 380 transforms supported** (was 265; the remaining 95 are chains to transforms absent from CLDR's `common/transforms`); the transforms oracle is 137 cases / 20 lookups / 285-id list (sha256 `ae3d728e…`). `surfaces.json` unchanged (182).

## [v0.1.27](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.27) — 2027-01-01

`surfaces.json` gains the `xliff_export` and `xliff_import` rows (rhoella/rhoella#464, the Ruby-only `Rhoella::Xliff.export` / `.import` XLIFF 2.2 + `pgs:1.0` round-trip; 182 surfaces). `RUNTIME-CONTRACT.md` unchanged.

## [v0.1.26](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.26) — 2027-01-01

`surfaces.json` gains the `migrate_icu_mf1` row (rhoella/rhoella#465, the Ruby-only `Rhoella::Migrate.icu_mf1` ICU MessageFormat 1 → MF2/Fluent converter; 180 surfaces). `RUNTIME-CONTRACT.md` unchanged.

## [v0.1.25](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.25) — 2027-01-01

`RUNTIME-CONTRACT.md` segmentation section updated for the Unicode 18.0.0 UAX #29/#14 rule revisions (rhoella/rhoella-cldr#177, rhoella/rhoella#475): the GB9c ruling is closed — the CLDR 49.1 grapheme rule 9.3 carries the Unicode 18 final `\p{InCB=Linker} \p{InCB=Extend}* × \p{InCB=Consonant}` text (rhoella-cldr 0.2.54), the UCD 18.0.0 grapheme break tests pass 853/853 with 0 ruled, and the Node `Intl.Segmenter` gate carries the `icu-gb9c-revision` ruling for the 3 cases where ICU 78.3 (Unicode 17) still applies the pre-revision rule. The 281-case oracle is unchanged (sha256 `6a5623…`). `surfaces.json` unchanged.

## [v0.1.24](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.24) — 2026-12-31

`surfaces.json` regenerated with all four legs wired: the five segmentation rows (`grapheme_boundaries`, `word_boundaries`, `sentence_boundaries`, `line_break_opportunities`, `segment`) and the seven transforms/unit-conversion rows (`transforms`, `transform_lookup`, `transliterate`, `convert_unit`, `convert_unit_to_parts`, `convert_unit_to_preferred`, `unit_quantity`) now carry their Rust, TypeScript and Python export names beside the Ruby column (rhoella/rhoella#442, #445) — 179 surfaces, all four main legs filled for the 12 new rows.

## [v0.1.23](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.23) — 2026-12-31

The CLDR transforms and unit-conversion contract (rhoella/rhoella#445): `RUNTIME-CONTRACT.md` gains the section — the seven surfaces (`transforms`, `transform_lookup`, `transliterate`, `convert_unit`, `convert_unit_to_parts`, `convert_unit_to_preferred`, `unit_quantity`), their errors, and the two oracles (`tools/transforms_oracle.rb`: 119 cases + 19 lookups + the 265-id supported list + 4 error cases; `tools/unit_conversion_oracle.rb`: 600 cases + 11 error cases); `surfaces.json` adds the seven rows (179 total; the Ruby column filled, the other legs null until their ports land). The segmentation section's documented rulings drop the Line_Break `@missing` item fixed by rhoella-cldr 0.2.52 (19,337 pass / 9 ruled).

## [v0.1.22](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.22) — 2026-12-31

The Unicode text segmentation contract (rhoella/rhoella#442): `RUNTIME-CONTRACT.md` gains the segmentation section — the five surfaces (`grapheme_boundaries`, `word_boundaries`, `sentence_boundaries`, `line_break_opportunities`, `segment`), the Unicode code point offset convention, the locale-override ladder and the rule semantics (numeric id order, the ignore/remap rules, textual variable inheritance) — and `surfaces.json` adds the five segmentation rows (172 rows total; the Ruby column filled, the other legs null until their ports land). The 281-case oracle is generated by `tools/segmentation_oracle.rb` in rhoella/rhoella and replayed by every leg.

## [v0.1.21](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.21) — 2026-12-31

The Fluent default-function oracle `semantics/expected/fluent-functions.json` (rhoella/rhoella#441, generated by `tools/fluent_functions_oracle.rb` through `tools/gen_vectors.rb`): 166 `NUMBER` cases — the Intl.NumberFormat option subset (fraction and significant digits, `signDisplay`, `style` percent/currency/unit with `currencyDisplay`/`unitDisplay`, `notation` scientific/engineering/compact with `compactDisplay`, `numberingSystem`, `useGrouping`, locale symbols) — and 133 `DATETIME` cases (ISO-8601 input, `dateStyle`/`timeStyle`, component skeletons, hour cycles, `timeZoneName`, day periods, `CldrError` where the package lacks the locale), each case carrying the raw pattern, the options and the expected render or error. `RUNTIME-CONTRACT.md` documents the extended `Rhoella::Functions` registry (`NUMBER`, `DATETIME`, `SPELLOUT`, `ORDINAL`, `LIST`; `DEFAULT` carries all five). Every leg replays the oracle byte-identically.

## [v0.1.20](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.20) — 2026-12-31

`surfaces.json` — the cross-leg public surface parity matrix (rhoella/rhoella-rs#127): one row per public surface (canonical snake_case id plus the exported name in each of ruby, rust, ts, python, wasm, or null), generated from the four legs' sources by `rhoella/tools/surface_manifest.rb`. Each leg's CI diffs its extracted surface against its column; a surface present in three or more of the four main legs is required in all four (the two punctuation canonical-JSON/digest exceptions are recorded in the generator).

## [v0.1.19](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.19) — 2026-12-30

The behavior layer records its upstream pin and skip rulings in `upstream/behavior/manifest.json` (rhoella/rhoella#444): the fluent-rs commit `0f87afbbc3fe7d20c61a3fc75cb5d0e123aefdda` (checked against upstream HEAD on 2026-12-30 — still current, the 17 fixture files are unchanged), each fixture's sha256, the gated assert counts (175 pass, 4 skipped: whole-suite `bomb` 1, upstream 3) and the five overridden upstream flags. Message references now isolate in the canonical expectation (`bar = { foo } Bar` → `\u2068Foo\u2069 Bar`, nested references compose), closing three upstream skips (`isolating.yaml`'s message-reference, date-typed variable and complex interpolation cases); the three remaining upstream skips carry documented rulings (`allowOverrides`, the `{???}` null-value fallback, the attribute-only null-value assert — the null-value ruling returns nil) plus the `bomb` suite's ruling. `RUNTIME-CONTRACT.md`'s "Documented skip classes and rulings" is rewritten to match, and every port runner gates on the pinned counts (a new skip fails the run).

## [v0.1.18](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.18) — 2026-12-27

The official Unicode MessageFormat 2 conformance suite is vendored under `mf2/` (rhoella/rhoella#411): the 16 `unicode-org/message-format-wg` `test/tests/*.json` files at `f7de92a0593b` (462 cases), byte for byte, with `mf2/manifest.json` recording the commit and each file's sha256. The four legs read this snapshot's copy (seal-verified) and run it against their MF2 engines.

## [v0.1.17](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.17) — 2026-12-14

The punctuation family adds the `reading_comma` role to `pause.roles` across all 11 profiles (`word` on `ara/deu/eng/est/fra/rus/spa`, `clause` on `jpn/zho-*`, `rhoella/rhoella#162`) and expands `expected/punctuation.json` lookup vectors for scriptful structural matching (`en-Latn`, `en-Latn-US`, `ja-Jpan`, `ja-Jpan-JP`).

## [v0.1.16](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.16) — 2026-12-14

The punctuation family carries the complete role vocabulary alignment (rhoella/rhoella#158): every profile's every variant binds `pause.roles` (core + optional set, explicit `null` where the tradition lacks a role), `range.roles` (`numeric_range`, `related_item_span`, `compound_name`, `word_internal_join` — the Latin profiles' dangling `en_dash_no_spaces`/`hyphen` targets rename to the real form keys `one_char`/`short` with `no_spaces: true`; `jpn-Jpan` gains `range.forms`/`roles`; `zho-Hant-TW` binds the census-attested 甲式 roles; `zho-Hant-HK` aligns with GB/T 4.13), `dash.roles.flow_break` (explicit `null` under jis — JIS prescribes no dash construct), `ellipsis.roles.omission`, and `boundary_spacing.roles.cjk_latin_separator` with explicit `between: [cjk, latin]` rules (aki in Japanese, none in Chinese). The canonical-JSON family and lookup digests move with the profile bytes; the ports re-embed from this snapshot.

## [v0.1.15](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.15) — 2026-12-13

The punctuation family carries the completed pause role vocabulary (rhoella/rhoella#134): every profile's every variant binds the full core set — `clause_boundary`, `parallel_clauses`, `word_boundary`, `enumerated_items`, `itemized_items` — with the running/itemized enumeration split (Chinese 顿号 vs 分号; English comma vs semicolon; Japanese 中点 vs the reading comma — the tradition has no semicolon). The canonical-JSON family and the lookup vectors re-embed; the digests in `punctuation.json` move with them.

## [v0.1.14](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.14) — 2026-12-12

The error vectors pin the MESSAGE, not just the class: every error entry in `core.json` and `errors.json` carries `error_message` beside `error`, and three reachable cases join — an unknown attribute (`unknown attribute "no-such-attr" on "greeting"`), a missing attribute reference (renders its source form) and the budget bomb (`too many placeables`, `resources/bomb.ftl`). The Python leg had been rendering `'single-quoted'` ids where the reference prints `"double"`; the text is contract now.

## [v0.1.13](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.13) — 2026-12-12

The surrogate-straddle cases join `parse-errors.json`: pairs of UTF-16
surrogate halves split across two adjacent placeables render the astral
emoji (the reference merges adjacent text; rhoella-rs#38), with the
lone-surrogate and text-between U+FFFD shapes beside them. The gem's
native guard kept these patterns off the native lane; the core now
pairs, and every leg's parity suite consumes the same vectors.
D83D"}{" DE02"}`-shaped pairs across adjacent placeables render the astral emoji (the reference merges adjacent text; rhoella-rs#38), with the lone-surrogate and text-between U+FFFD shapes beside them. The gem's native guard kept these patterns off the native lane; the core now pairs, and every leg's parity suite consumes the same vectors.

## [v0.1.12](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.12) — 2026-12-12

The parse-error message vectors: `semantics/expected/parse-errors.json` — 40 self-contained raw-pattern cases carrying the reference's exact error text (the wording, the inspect form of an expected character, and the ten-back/twenty-forward CHARACTER context window, multibyte included) plus the argument-grammar value cases (`{ NUMBER(IDENTITY(1)) }` renders `NUMBER()`). The class-only error vectors let three legs drift to "near" where the reference says "at"; this artifact pins the text itself.

## [v0.1.11](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.11) — 2026-12-11

The punctuation family carries the audit corrections of 2026-12-11. The deu-Latn separator authority no longer cites a fabricated DIN 5008 section number (the enumeration-comma rule stands verified without one); the deu-Latn number-grouping note now records the retrieved DIN practice — quantities with decimals group with spaces (`24 298,412 56`), money amounts with the point (`51.397,30 €`) — beside the CLDR 49 point the renderer follows. The est-Latn profile drops its false engine-overlay baseline: no i18n-et overlay exists in the engines, so the profile is prescribed from ÕS/EKI alone (provenance `prescribed`). The rus-Cyrl quote note records the Rules § 193 nuance: ёлочки are the printed-text marks; лапки are, as a rule, the handwritten convention, serving the nested level in print. The three profile JSONs, the family manifest and the affected lookup digests regenerate; no API change.

## [v0.1.10](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.10) — 2026-12-11

The punctuation family grows to **eleven profiles**: `deu-Latn` and the five ITU official languages beyond English (`ara-Arab`, `fra-Latn`, `rus-Cyrl`, `spa-Latn`) join, with `est-Latn`; the lookup table grows to 47 lanes covering the structured language+script+country resolution, the legacy map, and the named misses.

## [v0.1.9](https://github.com/rhoella/rhoella-testsuite/releases/tag/v0.1.9) — 2026-12-11

The context suite closes at this snapshot: `Bundle#has_message?`, the construction-error list (Parser and Overriding records), attribute-level recovery, and the first-definition-wins rulings. The reference and every port runner count 172 passing, 7 skipped (the ruled bomb divergence plus the upstream fixture flags) — the single-digit target the roadmap set.

