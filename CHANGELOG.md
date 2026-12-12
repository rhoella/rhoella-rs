# Changelog

Every notable change is documented here, newest first. The GitHub
Release objects are the canonical record — this file mirrors them
(rhoella/rhoella-rs).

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

