# ICU4X differential harness — rhoella vs ICU4X 2.4

`rhoella-rs#126`. ICU4X is the strongest competitor in the Rust
localization space; this harness compares rhoella against it on the four
CLDR surfaces where the two engines overlap, over fixed corpora, and
fails on any difference no documented cause explains.

Run:

```sh
cargo run --release --manifest-path benches/icu4x/Cargo.toml -- --check --json icu4x-differential.json
```

`--check` exits non-zero when an UNDOCUMENTED difference remains; the
`icu4x` job of `.github/workflows/bench.yml` runs it on every push to
`main` and every pull request touching `src/`, `benches/`, `Cargo.toml`
or the workflow, and uploads `icu4x-differential.json` as the
`icu4x-differential` artifact. `--suite plural|collation|date|names`
limits the run and `--locales a,b` overrides the locale list.

## The two sides

| | version | data |
|---|---|---|
| rhoella | the crate under test (this repository) | the sealed CLDR **49.1.0** package (`tests/cldr-data`, rhoella-cldr 0.2.52), root collation UCA 16.0.0 |
| ICU4X | `icu` 2.4.0 (`icu_collator` 2.4.1, `icu_datetime` 2.4.0, `icu_plurals` 2.4.0, `icu_experimental` 0.7.0), compiled data | CLDR **49.0.0**, Unicode 18.0.0 (the data crates' `[package.metadata.sources]`) |

The one-dot CLDR difference (49.0.0 vs 49.1.0) is the source of most
ruled differences below.

## What is compared

| suite | rhoella API | ICU4X API | corpus | cases |
|---|---|---|---|---:|
| `plural` | `rhoella::plural_category(number, locale, "cardinal" \| "ordinal")` | `icu::plurals::PluralRules::try_new_cardinal` / `try_new_ordinal` → `category_for(&Decimal)` | the 304-number corpus of `tools/intl_differential_gate.rb` (0..200, large magnitudes, decimals to v=3, negatives) × the 96 baked locales × cardinal + ordinal | 58,368 |
| `collation` | `rhoella::cldr_data::collation_compare(a, b, locale)` sorted order | `icu::collator::Collator::compare` sorted order | the 417-string corpus (Latin accents/case, tailoring letters, contraction families, Greek, Cyrillic, Arabic, Hebrew, Devanagari, Thai, Hangul, Hiragana/Katakana, Han, digits, punctuation, mixed-case words) × root + the 63 baked tailoring locales (`collation/*.json`, including `de-u-co-phonebk`) | 64 |
| `date` | `rhoella::cldr_data::date_skeleton(locale, skeleton)` pattern → field sequence and field styles | `icu::datetime::DateTimeFormatter` / `NoCalendarFormatter` with the semantic field set (`YMD::short/medium/long`, `YMDE::medium`, `YM::short`, `D::short`, `E::short`, `T::hms` with `HourCycle`) | the 12 skeletons of `tools/intl_differential_gate.rb` — 7 date + 2 time expressible; `Eh`/`EH` (hour-only) and `GyMMM` (era) recorded as surface gaps — × 96 locales × two instants (2026-06-14 15:45:30, 2026-01-05 09:05:07) | 1,343 |
| `names` | `rhoella::display_name(code, locale, kind)` | `icu::experimental::displaynames::multi::{LanguageDisplayNames, ScriptDisplayNames, RegionDisplayNames}` | 80 language codes, 36 script codes, 78 territory codes × the baked locales (95: ICU4X `DisplayNames` is unavailable for `bo`) | 18,430 |

Contract notes:

- **Plural**: the operand strings are the same canonical decimals the
  Node `Intl.PluralRules` gate uses; ICU4X receives the exact decimal
  through `icu::decimal::input::Decimal` → `PluralOperands` (so visible
  fraction digits are preserved, `1.0` → v = 1).
- **Collation**: sort-key bytes differ by design between the engines
  (different encodings); the comparable contract is the **order**. Both
  engines sort the same corpus independently; a difference is recorded
  as an inverted adjacent pair of the ICU4X order (the pair rhoella
  orders the other way), up to 8 pairs per locale.
- **Date skeleton shape**: rhoella bakes the CLDR raw
  `availableFormats` pattern for a skeleton (`yMMMd` → `"d. MMM y"`);
  ICU4X composes its own pattern for a semantic field set and a length
  (`fieldsets::YMD::medium()`). The comparable contract is the output
  **shape** — the ordered field sequence (year, month, day, weekday,
  hour, minute, second, day period) and the field **styles** (year
  width, month/weekday style, day/hour padding). The ICU4X shape is
  detected by differential probing: dates that differ in exactly one
  field are formatted and the changed tokens read (probes chosen so the
  weekday is held constant: `1998-06-14` is 28 years before the base
  and falls on the same Sunday, `2026-06-07` is the previous Sunday,
  `2027-02-14` is a Sunday in February 2027, `2026-05-14` is a Thursday
  in May 2026; for time, hour 14 vs 15, minute +1, second +1 and
  03:45:30 for the day-period token). No locale names or digit scripts
  are parsed. The comparison forces ICU4X's gregorian calendar
  (`CalendarAlgorithm::Gregory`): ICU4X otherwise picks the locale's
  default calendar (`fa` → Persian, `th` → Buddhist) while rhoella's
  `date_skeleton` patterns are the gregorian `date-formats` records.
- **Display names**: `Style::Long` (ICU4X default), `Fallback::None`
  so a missing name is `none`, comparable with rhoella's `None`.
  ICU4X 2.4 carries **no currency display names** (its displaynames
  module has language, script, region, variant and locale names only) —
  recorded as a not-applicable row, not compared.

## Results (2026-12-31)

78,205 cases, 77,550 agree, 655 differ — **every difference is ruled
(0 undocumented)**.

| suite | cases | agree | differ | ruled | undocumented |
|---|---:|---:|---:|---:|---:|
| plural | 58,368 | 58,034 | 334 | 334 | 0 |
| collation | 64 | 63 | 1 | 1 | 0 |
| date | 1,343 | 1,035 | 308 | 308 | 0 |
| names | 18,430 | 18,418 | 12 | 12 | 0 |

### Ruled differences by cause

| cause | count | where |
|---|---:|---|
| `plural-signed-n` | 145 | negative numbers whose rule tests the signed operand `n` (e.g. en ordinal `-1`: rhoella `other` — `n % 10` on a negative `n` is negative — vs ICU4X `one`) |
| `icu4x-sr-latn-lookup` | 107 | `sr-Latn-ME`: ICU4X resolves the script-qualified locale to the root `other` table for every number; rhoella resolves the Serbian table via the subtag ladder (`sr` and `sr-Cyrl-ME` resolve to the Serbian table in ICU4X too) |
| `plural-rational-range` | 45 | decimal operands inside integer ranges: ar, be, ga, lt, lv, mt (`3.5` in `n % 100 = 3..10` — rhoella's continuous rational range match gives `few`/`many`/`zero`, ICU4X requires an integer in the range and gives `other`/`one`/`many`) |
| `plural-locale-collapse` | 37 | `pt-PT`: rhoella's plural lookup collapses the locale to `pt` (`one: i = 0..1` → `0` is `one`); ICU4X resolves pt-PT's own table (`one: i = 1 and v = 0` → `0` is `other`) |
| `semantic-skeleton-length` | 18 | hour padding on the time skeletons: `hms` (12-hour) rhoella numeric vs ICU4X padded in 11 locales (it, it-CH, es-AR, es-MX, af, bs, gu, lt, sr, sr-Cyrl-ME, sr-Latn-ME); `Hms` (24-hour) rhoella padded vs ICU4X numeric in 7 locales (zh-Hant, es, es-CO, bn, et, mk, my) |
| `semantic-skeleton-order` | 2 | `hms`: es-AR — rhoella's raw pattern `hh:mm:ss` carries no day period, ICU4X's 12-hour formatter appends `p. m.`; tr — rhoella's pattern `a h:mm:ss` places the day period first (`ÖS 3:45:30`), ICU4X places it last (`3:45:30 ÖS`) |
| `fr-ca-backwards-secondary` | 1 | fr-CA, the đ/ð pair: ICU4X's fr-CA collator (backwards secondary) orders `ð` before `đ`; rhoella (and both engines' root collation) order `đ` before `ð` |
| `icu4x-surface-gap` | 288 | not-applicable rows: `Eh`/`EH` (hour-only time — ICU4X time precision starts at minute) and `GyMMM` (era — ICU4X semantic field sets carry no era) × 96 locales |
| `icu4x-data-gap` | 12 | English script display name for `Thai`: ICU4X returns none (12 en-* locales), rhoella gives "Thai" |

### Notes

- 96 locales compared everywhere except names (95 — ICU4X
  `DisplayNames` is unavailable for `bo`); `mt` has no baked
  `date_skeleton("yMMMMd")` pattern, so that row is recorded as a note
  rather than a case.
- Every other skeleton the semantic field sets can express (yMd, yMMMd,
  yMMMMd, yMMMEd, yM, d, E, Hms, hms) and every other display-name code
  agrees in field shape and style / name across all locales — including
  the collation order of all 63 tailorings on the 417-string corpus
  except the one fr-CA pair.

### What the differences mean

- The three plural operand/lookup causes are the three findings
  recorded by the Node `Intl.PluralRules` differential gate
  (rhoella/rhoella#455): rhoella's plural evaluation keeps the sign in
  `n`, matches `a..b` ranges continuously over rationals, and collapses
  the locale to its language subtag. The ICU4X harness confirms all
  three independently and adds the script-qualified Serbian lookup,
  which is an **ICU4X-side** observation (ICU4X returns `other` for
  every number of `sr-Latn`/`sr-Latn-ME`; CLDR's plural rules are
  language-level, and rhoella's subtag ladder resolves them).
- The date differences follow the two engines' different contracts:
  ICU4X semantic skeletons resolve their own patterns (padding/styles)
  and compose their own field sets (day-period placement), while
  rhoella bakes the raw CLDR `availableFormats` pattern — both are
  correct readings of their own contracts.
- The fr-CA `đ`/`ð` order and the missing English `Thai` script
  display name are **ICU4X-side** observations recorded here as
  rulings; the same facts are not filed upstream.
- The ICU4X harness compares CLDR data, not Fluent/MF2 messages:
  ICU4X publishes no message formatter; the four-way benchmark board
  (`benches/fourway/`, [docs/benchmarks.md](benchmarks.md)) covers the
  message-formatting comparison against fluent-rs and the JS engines.
