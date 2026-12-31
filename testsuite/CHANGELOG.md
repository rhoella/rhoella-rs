# Changelog

Every notable change is documented here, newest first. The GitHub
Release objects are the canonical record — this file mirrors them
(rhoella/rhoella-testsuite).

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

