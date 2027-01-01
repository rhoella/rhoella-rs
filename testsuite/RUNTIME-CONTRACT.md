# Runtime contract

How a runtime consumes this suite, and what every file in it means.

## Directory layout

    manifest.json                     # upstream parse-layer classification (generated)
    semantics/
      resources/*.ftl                 # resolution-layer source documents
      expected/core.json              # resolution vectors (generated, machine-readable)
      expected/errors.json            # error-path vectors (generated, machine-readable)
      expected/punctuation.json       # punctuation lookup vectors (generated)
      resources/punctuation/          # the sealed punctuation profiles (canonical JSON + manifest)
    upstream/
      fixtures/*.ftl + *.json         # projectfluent/fluent parse fixtures + AST dumps
      behavior/*.yaml                 # fluent-rs resolution ("behavior") suite
      behavior/defaults.yaml          # behavior suite defaults
      behavior/manifest.json          # pinned commit, fixture sha256s, assert counts (175 pass, 4 skipped), overrides, ruling notes
      behavior/legacy-2019/           # frozen 2019 .ftl + .json behavior pairs (historical)
      IMPORT.md, LICENSE, NOTICE      # upstream parse-layer provenance + licensing
      behavior/IMPORT.md              # upstream behavior-layer provenance + licensing
      behavior/LICENSE-APACHE-fluent-rs

All paths are relative to the suite root. Runtime repos vendor the
suite with this layout verbatim, as the `testsuite/` directory at the
runtime repository root — tests reference fixtures through those paths
(for example `testsuite/semantics/resources/features.ftl`).

## Classification manifest (`manifest.json`)

One entry per upstream parse fixture, keyed by file name:

```json
{
  "any_char.ftl": {
    "upstream_entries": { "valid": 3, "junk": 0 },
    "upstream": "valid",
    "rhoella": "accept",
    "status": "conformant"
  }
}
```

- `upstream_entries` — the valid/Junk entry counts from the official
  upstream AST dump (`upstream/fixtures/<name>.json`).
- `upstream` — `valid` (no junk entries), `invalid` (no valid entries)
  or `mixed`.
- `rhoella` — `accept` if the reference parser parses the whole file,
  `reject` if it raises.
- `status` — the classification: `conformant`, `gap`, `partial-gap` or
  `lenient` (definitions in the suite README).

The manifest is generated, not hand-written: `tools/gen_manifest.rb`
in the [rhoella/rhoella](https://github.com/rhoella/rhoella) monorepo
triages every fixture against the Ruby reference and rewrites it. A
runtime asserting parity must reproduce these classifications exactly;
a committed manifest change that reflects engine drift fails the suite.

## Behavior fixtures (`upstream/behavior/*.yaml`)

The fluent-rs resolution suite, imported verbatim. Schema (full
definition in `upstream/behavior/IMPORT.md`):

```yaml
suites:            # named, recursively nested test groups
  - name: <suite name>
    resources:     # FTL sources added to every bundle in this scope
      - source: |-
          foo = Foo {$num}
    bundles:       # optional bundle configuration for this scope
    tests:
      - name: <test name>
        skip: true        # optional: upstream-marked divergent case
        resources: [...]
        asserts:
          - id: foo                 # message or term id ("-brand")
            attribute: attr         # optional
            args: {num: 3}          # optional external arguments
            value: <expected rendered string>
            errors: [...]           # expected resolution errors, in order
```

`defaults.yaml` holds the suite defaults (`useIsolating: false`,
`locales: [en-US]`).

### Documented skip classes and rulings

Every runner skips EXPLICITLY — a runner may not skip silently — and the
counts are gated against `upstream/behavior/manifest.json`. The reference
runner (`tools/run_behavior.rb` in rhoella/rhoella) defines the classes:

1. **whole-suite — `bomb`**: the billion-laughs fixture expects fluent-rs's
   partial render plus a `TooManyPlaceables` error (different from
   fluent.js). rhoella bounds the expansion by raising (the resource-bomb
   protection policy) and does not emit a partial render.
2. **upstream — fixture `skip: true` flags** not overridden:

   - `context/Bundle/allowOverrides/addResource allowOverrides is true` —
     `add_resource` refuses duplicate ids (`Overriding`, first definition
     wins), like fluent-rs's `add_resource`; the overrides capability is a
     separate API the fixture's bundle config cannot express.
   - `values_format/Formatting values/returns {???} when trying to format
     a null value` and `patterns/Complex string referencing a message with
     null value/returns the null value` — the null-value ruling: a direct
     format of a valueless message returns `nil` / `None` / `null`.

**Overridden upstream flags** (rhoella/rhoella#444): where the engine meets
the canonical expectation the case runs and must pass —
`isolating.yaml`'s message-reference, date-typed variable and complex
interpolation cases (message references isolate; nested references
compose), and the two `patterns.yaml` cyclic-selector suites (suite-level
flags the walker does not read; both pass).

At the `v0.1.19` snapshot the reference runner counts 175 asserts passing,
4 skipped (whole-suite `bomb`: 1; upstream: 3). Every port runner reports
and gates on the same counts against the same pinned snapshot; a new skip
needs a ruling here first.

## Parity vectors (`semantics/expected/`)

Machine-readable resolution vectors generated by the Ruby reference —
never hand-written. Two files:

- `core.json` — case id → `{ "message", "vars", "expected" }`:
  formatting, placeables, references, selectors, escapes,
  missing-variable fallback, term parameters, attribute references,
  depth chains, and the sealed-package CLDR surfaces (SPELLOUT,
  ORDINAL, LIST through the default registry; the `cldr-*` cases over
  `semantics/resources/cldr.ftl`).
- `errors.json` — case id → `{ "message", "vars", "error" }`: unknown
  messages, cycles, select-without-default; `error` is the reference
  error class name.

A conforming runtime loads `semantics/resources/<resource>.ftl`,
formats each case, and reproduces the map byte-for-byte.

### The punctuation vectors (`expected/punctuation.json`)

The punctuation profiles are l10n DATA, not algorithms, so their vectors
are lookup vectors over the resolved profiles:

- `profiles` — locale → the variant name list (in profile order).
- `lookups` — case id → `{ "locale", "variant", "profile" }` or
  `{ "locale", "variant", "error" }`. `profile` is the sha256 of the
  RESOLVED profile's canonical JSON (compact separators, keys sorted
  recursively) — the same value a port computes from its own loaded
  profile, so the alias ladder (`ja-JP`, `ja-JP-u-ca-japanese`,
  `zh`, `zh_CN`, `zh-Hans-CN`), the default-variant pick, the named
  variants and the two miss classes (`unknown-locale`,
  `unknown-variant`) are all exercised against one digest each.

The profiles themselves ship in the suite as canonical JSON:
`semantics/resources/punctuation/<locale>.json` (plus the family's own
`manifest.json`, whose `sha256` pins every file). Ports bundle this
family and checksum-verify it on load, exactly like the sealed gem
profiles they mirror. The vectors
are regenerated by `tools/gen_vectors.rb` in the rhoella/rhoella
monorepo (`ruby tools/gen_vectors.rb` from the monorepo root); the
committed vectors must always equal the regeneration output of the
pinned reference. The `v0.1.0` vectors were generated by
rhoella/rhoella at commit `198ad134dc52ed4dd355bad7369f1cb6ec0d7036`
(2026-11-29).

## Public API contract

The Ruby reference (`reference/ruby/rhoella.rb` in the
rhoella/rhoella monorepo) is the API contract; every port closes to
it. Enumerated public surface:

| Surface | Reference shape | Notes |
|---|---|---|
| `Rhoella.format(pattern, vars = {}, messages = {}, options = {})` | returns String | ad-hoc formatting of a raw pattern; `messages` maps ids to raw pattern strings; `options` carries `use_isolating` (default FALSE — normative publication, no display marks) and `locale` (default "en-US") as a final hash, keeping the vars bag a trailing literal |
| `Rhoella::Error`, `::ParseError`, `::ResolutionError`, `::FunctionError` | error classes | malformed raw patterns raise `ParseError`; unknown messages/attributes and resolution failures raise `ResolutionError`; invalid registered-function arguments raise `FunctionError` (rendered as the `FN()` fallback); the sealed package cannot serve a request → `CldrError`; rule syntax beyond the RBNF subset → `Rhoella::Rbnf::UnsupportedRuleError` (both propagate — loud, never silently wrong) |
| `Bundle.new(locales: ["en-US"], functions: Functions::DEFAULT.dup, use_isolating: false, transform: nil)` / `Bundle#add_resource(source)` | returns self | a duplicate message id records an `Overriding` error and the FIRST definition wins (fluent-rs's allowOverrides=false default). `transform` is fluent-rs's bundle-level transform option: a callable applied to the pattern's TEXT elements at format time — never to string literals, number literals, variables, function results or variant keys (the merged text run carries literal spans; only the text spans transform) |
| `Bundle#messages` | attr_reader | Hash id → Message |
| `Bundle#register(name, callable)` | returns self | registers a function callable (rendered positional args + named options as strings in, rendered string out); the registry is the only source of function behavior — no hard-coded builtins. A duplicate registration records an `Overriding` error and keeps the first |
| `Bundle#has_message?(id)` | returns Boolean | public messages only — terms, unknown ids, junk and the degenerate no-value shapes are never present; an entry counts when it carries a parsed value or at least one attribute with a parsed value (a message whose broken attribute was dropped still counts) |
| `Bundle#errors` | returns Array<Error> | the construction-error list (fluent-rs's bundle errors): `Error(type:, desc:)` records with `type` `"Parser"` (junk lines/entries, broken values, broken attributes — the attribute is dropped, the message keeps its recoverable parts — and the degenerate no-value/no-attribute-value shapes) or `"Overriding"` (duplicate message ids and function registrations). Format-time reference failures are NOT recorded here — the engine falls back to the placeable source form |
| `Bundle#functions`, `#locales`, `#use_isolating` | attr_readers | the registry starts as `Functions::DEFAULT` (`{"NUMBER" => …}`); locales drive the CLDR plural lookup; isolation defaults OFF (0.1.4: this engine feeds normative publication — see Bundle) |
| `Rhoella::Functions` | module | `NUMBER` (exact decimal math with the Intl.NumberFormat option subset: grouping, fraction/significant digits, signDisplay, style percent/currency/unit, notation scientific/engineering/compact, numberingSystem), `DATETIME` (Fluent DATETIME over the sealed date patterns/skeletons, UTC ISO-8601 input), `SPELLOUT`/`ORDINAL`/`LIST` (the sealed-package CLDR surfaces: RBNF spellout/ordinal, list conjunction) and `DEFAULT` (the default registry hash, all five) |
| `Rhoella::PluralRules` | module | package-fed compact CLDR rule strings (the sealed data package, cardinal + ordinal tables), no ICU; `category(number, locale, type = :cardinal)` → "zero"/"one"/"two"/"few"/"many"/"other"; `RULES` is the locale-keyed OVERRIDE table (empty by default; an entry wins over the package) |
| `Rhoella::Cldr` | module | the sealed-package loader: `release`, `locales`, `plural_rules(locale, type:)`, `calendar_symbols(locale)`, `list(items, locale:, conj:, style:)`, `spellout(number, locale:, ruleset:)`, `ordinal(number, locale:, ruleset:)`, `rbnf(locale)`, `verify!` — lazy, checksum-verified against `manifest.json` (the seal), deep-frozen artifacts |
| `Rhoella::Rbnf` | module | the CLDR RBNF evaluator (spellout subset): `Rule`/`RuleSet`/`Group`; rule syntax documented in `rhoella/rbnf.rb` (base values incl. `base/radix`, `<<`/`>>` + the four ruleset-reference shapes, decimal formats, `[optional]` and the TR35 `[left\|right]` alternative, `$(cardinal,…)$$` agreement; integers; multi-variant bodies cut at `;` render the citation variant); anything beyond it raises `Rhoella::Rbnf::UnsupportedRuleError` |
| `Rhoella.spellout(n, locale:, ruleset:)`, `Rhoella.ordinal(n, locale:, ruleset:)`, `Rhoella.calendar_symbols(locale)`, `Rhoella.plural_category(n, locale:, type:)`, `Rhoella.list(items, locale:, conj:, style:)` | module functions | the Kaleidl-style CLDR engine API over the package |
| `Rhoella::CldrError` | error class | the package cannot serve a request: unknown locale/ruleset, checksum mismatch, unknown list style/conjunction |
| `Rhoella::Punctuation` | module | the construct-typed punctuation profiles (authored, sealed, shipped with the gem — rhoella#90): `locales`, `variants(locale)`, `profile(locale, variant: nil)` (deep-frozen config; the default variant by default), `verify!`, `data_path=`, `reset!`. Lazy, checksum-verified against the profiles' own `manifest.json` (the seal); resolution order: explicit path → the gem's shipped profiles → `RHOELLA_PUNCTUATION_DATA`; the alias ladder (`ja-JP`→`ja`, `zh`→`zh-CN`) and right-subtag stripping resolve a locale tag to its tradition — never a silent fallback to another locale's punctuation |
| `Rhoella.punctuation(locale, variant: nil)` | module function | the loader's one-liner over `Punctuation.profile` |
| `Rhoella::Punctuation::Error` | error class | a locale or variant the profiles lack (naming what is available), a broken or missing seal, a profile shape that violates the fixed construct inventory |
| Array variable rendering | `", "` join | a fluent list variable renders as its elements joined with ", " (fluent.js semantics) — the join convention `LIST` consumes |
| `Bundle#format(id, vars = {}, attribute = nil)` | returns String, or nil | returns **nil** for a direct format of a no-value message (the null value, per fluent.js/fluent-rs — the ruling recorded in tools/run_behavior.rb); raises `ResolutionError` on unknown message or unknown attribute |
| `Bundle::Message` (`Struct(:id, :pattern, :attributes)`) | `#id`, `#pattern`, `#attributes` | `pattern` is the element list or nil (attributes-only NoValue); `attributes` maps attr → elements |
| `Parser.parse(source)` | array of Message | junk is silently dropped — the reference exposes NO junk metadata (classification is exercised through the manifest) |
| `Parser.new(raw)#references` | array of String | static analysis: message ids bare, term ids with their leading dash, member attributes stripped; selectors walked (selector expression, every arm, fallback); variables and function names excluded; first-appearance order, duplicates collapsed |
| `Parser.new(raw)#parse_elements(stop: nil)` | element list | the AST of a raw pattern (`stop: :arm` halts at variant boundaries) |
| `Parser.decode_units(units)` | String | UTF-16 code units → string; surrogate pairs recombine, lone surrogates decode to U+FFFD |
| Element AST | arrays | `[:text, s]` (or `[:text, s, spans]` when a merged run carries string-literal segments — spans are `[char_start, char_len, literal?]` triples in decoded-char space; only non-literal spans transform), `[:units, [int]]` (transient — the adjacent-text merge folds it into the run, including across string-literal boundaries, so a surrogate pair may straddle them), `[:var, name]`, `[:message_ref, id]`, `[:message_attr, id, attr]`, `[:term_ref, id, args]`, `[:term_attr, id, attr, args]`, `[:func_ref, name, args]`, `[:select, selector, [[key, elements]...], default]`; call-argument expressions additionally carry `[:message_attr, …]` and nested `[:func_ref, …]` |
| Call arguments | `{named:, positional:}` | `named` maps name → element; `positional` is an element list |
| `Budget` | `LIMIT = 1000` | bounds placeable resolutions per format; `#spend` raises `ResolutionError` past the limit |

Port-side additive accessors pin against this contract
(rhoella/rhoella#17; unit-pinned in each port's `test_api`):
`references` on every parsed Message (Parser#references over the
stored pattern, attributes excluded); junk-entry metadata
(`parseWithJunk` in rhoella-ts, `parse_with_junk` in rhoella-py — the
messages plus each dropped entry's id and raw source, making the
reference's silent drop introspectable); and the call-arguments
`named`/`positional` introspection.

## Unicode text segmentation (rhoella/rhoella#442)

The segmentation surfaces evaluate the sealed CLDR 49.1 rule chains
(`segmentation-rules.json`) over the sealed UCD 18.0.0 property tables
(`unicode-properties.json`; `docs/segmentation.md` is the full
contract). Every leg exports the same five surfaces and replays the
281-case oracle (`tools/segmentation_oracle.rb`) byte-identically:

| Surface | Reference shape | Notes |
|---|---|---|
| `grapheme_boundaries(text, locale: nil)` | Array of code point offsets | UAX #29 extended grapheme clusters; the list always starts with 0 and ends with the text length; `[0]` for the empty text |
| `word_boundaries(text, locale: nil)` | Array of code point offsets | UAX #29 default word boundaries; includes the non-word segments (whitespace, punctuation); no word-likeness classification |
| `sentence_boundaries(text, locale: nil)` | Array of code point offsets | UAX #29 default sentence boundaries; the CLDR abbreviation suppressions (`sentence_suppressions`) are a separate vocabulary the caller applies |
| `line_break_opportunities(text, locale: nil)` | Array of code point offsets | UAX #14 break opportunities: no 0 (LB2 never breaks at the start), ends with the text length (LB3); mandatory breaks included; `[]` for the empty text |
| `segment(text, kind, locale: nil)` | Array of String | the substrings between consecutive boundary offsets; kind `:grapheme` / `:word` / `:sentence` / `:line` (strings and the aliases `graphemes`, `words`, `sentences`, `lines`, `grapheme_cluster(s)` accepted); unknown kind → `ArgumentError` |

Offsets are **Unicode code point (scalar value) indices** — the Ruby and
Python character index, so an astral character counts as one. `locale:`
selects a baked CLDR override section (el, en-US-POSIX, ja, zh,
zh-Hant) through the subtag ladder; `nil` or a locale with no override
evaluates the root chain. The rules run in numeric id order (decimal
numbers: 8 < 8.1 < 15.3 < 15.11); the ignore rule `(?<X>[^SEP]) (IGN)*
→ ${X}` collapses attached ignore characters into their base character
for the later rules (UAX #29 §6.2 / UAX #14 LB9); the remap rule `(
$CM | $ZWJ ) → A` classifies unattached ignore characters as AL
(LB10); variable references resolve to the locale's final definition
(textual inheritance; a self-reference resolves to the previous
definition; an undefined variable is the empty set — CLDR 49.1's ja
word rules reference an undefined `$FE`).

**No documented differences remain against the UCD 18.0.0 default break
tests** — all 22,655 cases pass with 0 ruled (see `docs/segmentation.md`).
The three former rulings were fixed in the baked data: the Line_Break
`@missing` defaults (rhoella-cldr 0.2.52, U+1FFFD), the UAX #29 GB9c
revision (rhoella-cldr 0.2.54: grapheme rule 9.3 overridden to
`\p{InCB=Linker} \p{InCB=Extend}* × \p{InCB=Consonant}` — grapheme
853/853) and the UAX #14 LB12a final text (rhoella-cldr 0.2.56: line
rule 12.1 overridden to `[^ $SP $HY $HH] × $GL`, Change 187-C46; CLDR
49.1 carried `[^ $SP $BA $HY $HH] × $GL` — line 19,346/19,346). The ICU
differential (`tools/segmentation_gate.rb`) differs only where ICU's
dictionary break engines segment CJK/Thai/Lao/Khmer/Myanmar words and
where ICU 78.3 (Unicode 17) applies the pre-revision GB9c rule (3
cases, ruled `icu-gb9c-revision`).

## CLDR transforms and unit conversion (rhoella/rhoella#445)

The transliteration and unit-conversion surfaces evaluate the sealed
CLDR 49 data (`transforms.json` + `unicode-properties.json`,
`unit-conversion.json` + the existing `unit-preferences.json`). Every
leg exports the same surfaces and replays the oracles byte-identically:
the transforms oracle (`tools/transforms_oracle.rb`: 137 cases, 20
lookups, the 285-id supported list, 4 error cases) and the unit
conversion oracle (`tools/unit_conversion_oracle.rb`: 600 cases, 11
error cases).

| Surface | Reference shape | Notes |
|---|---|---|
| `transforms` | Array of Records | the 380 baked transforms sorted by id: id, aliases, backward_aliases, source, target, direction, visibility, variant, draft, supported |
| `transform_lookup(id)` | Record or nil | `{ "transform", "direction", "supported" }` through the alias index (CLDR ids, BCP 47 aliases, backward aliases, script short names, case-insensitive, the predefined operations); nil for an unknown id |
| `transliterate(text, id)` | String | the rule engine (UnicodeSet string elements, `Any-Title`, `\xHH` escapes, quoted backslashes, the width special-inverse pair); `Transforms::UnknownTransformError` for an unknown id, `Transforms::UnsupportedTransformError` for an unsupported transform (the `supported` flag names the compiled scope — 285 of 380; only transforms chaining to transforms the package lacks are unsupported) |
| `convert_unit(value, from:, to:)` | String | a plain decimal: exact rational arithmetic rounded half-up to 15 significant digits (12 for the Beaufort scale); `UnitConversion::UnknownUnitError` / `IncompatibleUnitsError`, `ArgumentError` for a mixed id or a non-numeric value |
| `convert_unit_to_parts(value, from:, to:)` | Array of `{ "unit", "value" }` | mixed-unit chain (a mixed unit id or an Array of ids); each part but the last is the truncated count, the sign applies to each part |
| `convert_unit_to_preferred(value, from:, locale:, usage:)` | `{ "unit", "parts" }` | the TR35 unit-preference selection (usage alias, usage truncation, `geq` thresholds compared in base units against the absolute value, a mixed candidate decomposed); the base unit when the locale or quantity has no preference list |
| `unit_quantity(unit)` | String or nil | the unit's CLDR quantity (category) |

## Unicode normalization (rhoella/rhoella#470)

The four predefined transforms `NFC`, `NFD`, `NFKC` and `NFKD` (through
`transliterate(text, "NFC")` and the rule filters `::NFC;` / `::NFD;` /
`::NFKC;` / `::NFKD;`) evaluate the **baked UCD 18.0.0 tables** on every
Ractor — main and worker alike — never the host runtime's own Unicode
normalizer: the canonical decomposition and combining-class tables
(`Collation::NFD_DECOMPOSITIONS` / `CANONICAL_COMBINING_CLASSES`, 2,081
decompositions and 1,002 nonzero combining classes) plus the sealed
`normalization.json` artifact of rhoella-cldr 0.2.57 (the 3,901
compatibility decompositions and the 1,120 `Full_Composition_Exclusion`
code points; `Rhoella::Cldr.normalization`). NFKD expands compatibility
decompositions recursively through the canonical table, applies Hangul
decomposition algorithmically and canonically orders the result; NFC and
NFKC compose with the canonical composition pairs (Hangul composed
algorithmically) skipping any composite in the composition-exclusion set.
The whole of UCD 18.0.0 `NormalizationTest.txt` passes in the reference
(`tools/normalization_gate.rb`, 20,171 / 20,171, main == worker).

Every leg replays `testsuite/fuzz/normalization-oracle.json`
(1,259 cases, generated by `tools/normalization_oracle.rb` from the
reference): curated specials — the 68 compatibility entries new in UCD
18.0.0, the 34 combining classes new in UCD 18.0.0, a sample of the
composition exclusions and their canonical decompositions, Hangul,
singleton decompositions and the U+212B / U+00C5 composition shadow,
multi-class reorderings, compatibility strings and astral forms — plus
a systematic slice of `NormalizationTest.txt` (Parts 0, 3, 5 complete;
Part 4 every 3rd line; Part 1 every 50th; Part 2 every 25th). Each
case is `{ "input": [code points], "nfc": [...], "nfd": [...],
"nfkc": [...], "nfkd": [...] }`; a leg's four operations must reproduce
every array byte-for-byte. Like the other `fuzz/` fixtures the oracle
is not part of the published snapshot — the ports copy the JSON into
their fixtures (`fixtures/normalization-oracle.json`), as with the
family oracles.

## Locale-aware case mapping (rhoella/rhoella#496)

`case_map(text, type, locale: nil)` maps text under the Unicode 18.0.0
full case mappings baked in rhoella-cldr `casing.json` (`simple`
upper/lower/title, the 120 SpecialCasing entries, the C+F case-folding
entries and the Turkic T entries) and the `unicode-properties.json`
`Cased` / `Case_Ignorable` / `Soft_Dotted` / `Canonical_Combining_Class`
tables — never the host runtime's own case functions. `type` is `upper`,
`lower`, `title` or `fold` (an unknown type is an `ArgumentError`);
`locale` contributes only its language subtag, which selects the `tr`,
`az` and `lt` special-casing entries (no locale ladder; `nil` is root).

Semantics: `upper`/`lower` select the applicable SpecialCasing entry
(language- and condition-tagged entries before the plain root entry)
else the simple mapping; `title` titlecases the first `Cased` code point
of every UAX #29 word boundary segment and lowercases the rest of the
segment; `fold` applies the full case folding, with the two Turkic
entries overriding for `tr`/`az`. The conditional rules are
`Final_Sigma`, `After_Soft_Dotted`, `After_I`, `More_Above`,
`Before_Dot` and `Not_Before_Dot` (Unicode Standard §3.13): backward
scans skip case-ignorable characters for `Final_Sigma` and characters of
combining class neither 0 nor 230 for the others; forward scans stop at
combining class 0 or 230.

Every leg replays `testsuite/fuzz/case-oracle.json` (8,737 cases,
generated by `tools/case_oracle.rb` from the reference): each case is
`{ "locale": "und"|"tr"|"az"|"lt"|"el", "type", "input": [code points],
"output": [code points] }`. The Node `Intl` differential gate
(`tools/case_gate.rb`, `toLocaleUpperCase`/`toLocaleLowerCase` across
`en`, `tr`, `az`, `lt`, `el`) differs only under the one documented
ruling `el-uppercase-tailoring` — ICU's Greek uppercase tailoring strips
diacritics and normalises U+2126 — which `case_map` does not implement
(the Unicode default mappings are the contract).

## Catalog workflow and supplementary register (rhoella/rhoella#497, #498)

The catalog workflow surfaces run over the Fluent parser (the first
definition of a duplicate id wins; terms keep their leading `-`):

- `qa_catalog(source_text, target_text, source_locale:, target_locale:)`
  — findings ordered in three phases: (1) parser diagnostics, source
  then target (`code: "parse-error"`, `side`: `"source"`/`"target"`,
  `detail`: the diagnostic message); (2) every source entry in source
  order — `missing-message`, then `missing-attribute` (source attribute
  order), `extra-attribute` (target attribute order), then the value
  part and each common attribute in source order: `identical-to-source`
  (messages only, normalized tree equal), `missing-variable`,
  `extra-variable`, `missing-term`, `extra-term` (sorted set
  differences, `detail` the name); (3) every target entry in target
  order — `extra-message`, then `missing-plural-arm` for each NUMBER
  select at any depth of the entry's value and attributes, one finding
  per missing category of the target locale's CLDR cardinal rules plus
  `other`, sorted (`detail` the category; skipped when the package has
  no rules for the locale). Each record is
  `{code, entry, attribute, detail, side}`.
- `diff_catalog(old_text, new_text)` — changes ordered: every old entry
  in old order (`removed`, else `changed-value`, then attributes sorted
  by name: `removed-attribute` / `added-attribute` / `changed-attribute`,
  and for the changed value present on both sides and each common
  attribute the part diff `variable-removed`, `variable-added`,
  `term-removed`, `term-added`, `arm-removed`, `arm-added`), then the
  new-only entries in new order (`added`). Each record is
  `{code, entry, attribute, detail}`. Parser diagnostics are not
  reported.
- `pseudo_localize(text)` — the fixed one-to-one accent map of the 52
  ASCII letters (a→á … z→ź, A→Á … Z→Ź); every other code point is
  unchanged.

The CLI (`rhoella qa`, `rhoella diff`) prints one line per record —
`CODE: entry[.attribute]` plus ` (detail)` when non-empty, `parse-error:
side: message` for a diagnostic — then `qa: N finding(s)` / `diff: N
change(s)`; `--json` prints `{source, target, findings, summary}` /
`{old, new, changes, summary}`. `qa` exits 1 on findings, 0 clean;
`diff` exits 0; both exit 2 on a usage error or missing file.

Every leg replays `testsuite/fuzz/catalog-workflow-oracle.json` (14
`qa`, 6 `diff`, 5 `pseudo` cases, generated by
`tools/workflow_oracle.rb`).

The supplementary register surfaces — `script_metadata(script)`,
`territory_info(territory)`, `primary_zone(territory)`,
`calendar_data(calendar)`, `code_mappings(code)`,
`language_group(group)`, `language_groups(language)` — are plain
code lookups over the six sealed register artifacts (rhoella-cldr
0.2.58), returning the record (or string / code array) or `nil` for an
unknown code — no subtag ladder, no fallback. Every leg replays
`testsuite/fuzz/supplementary-register-oracle.json` (1,496 cases,
`{surface, arg, want}`, generated by `tools/register_oracle.rb`).

## How a runtime consumes the suite

1. Vendor this repository's content as the `testsuite/` directory at
   the runtime repository root, pinned to a `v`-prefixed tag of this
   repository.
2. In CI, clone this repository at the pinned tag and verify the
   vendored copy (the diff excludes only the clone's `.git` metadata —
   every content file must match):

       git clone https://github.com/rhoella/rhoella-testsuite.git ../rhoella-testsuite
       git -C ../rhoella-testsuite checkout --detach "$TESTSUITE_REF"
       diff -r -x .git testsuite ../rhoella-testsuite

3. Run the runtime's parity suite against the vendored copy: its
   upstream classifications must match `manifest.json` exactly and its
   resolutions must reproduce `semantics/expected/` byte-for-byte.

The diff gate fails loudly on drift; refresh the vendored copy only by
re-syncing from a published tag of this repository.

## Versioning

- `VERSION` — the current suite version (`0.1.0`).
- Tags — `v`-prefixed (`v0.1.0`), annotated, one per content tranche.
- Consumers pin a tag (`TESTSUITE_REF`) and bump it deliberately with
  each adopted tranche; a tag is immutable once published.
- Content changes are developed in the rhoella/rhoella monorepo
  working copy (`testsuite/`), verified there by the reference tools,
  then published here as the next version.
