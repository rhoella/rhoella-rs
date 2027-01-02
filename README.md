# rhoella-rs

[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/rhoella/rhoella-rs/badge)](https://scorecard.dev/viewer/?uri=github.com/rhoella/rhoella-rs)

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
NUMBER/DATETIME default registry and the engine API:

    use rhoella::{spellout, ordinal, list, plural_category, calendar_symbols};

    spellout(42, "ja", "spellout-cardinal");   // 四十二
    ordinal(1, "en-US", "spellout-ordinal");   // first
    list(&["ISO", "IEC", "ITU"], "en-US", "and", "standard");  // ISO, IEC, and ITU
    plural_category("1", "en-US", "cardinal"); // one
    calendar_symbols("en")?;                   // months / days / dayPeriods

The same five functions are registered in every Bundle's default
registry, so `{ SPELLOUT($n) }` and `{ DATETIME($d, dateStyle: "medium") }`
render inside messages directly; a Bundle's registry is the only
source of function behavior. `NUMBER` carries the Intl.NumberFormat
option subset Fluent specifies (locale symbols, fraction and
significant digits, `useGrouping`, `signDisplay`, `style` percent /
currency / unit with `currencyDisplay` / `unitDisplay`, `notation`
scientific / engineering / compact with `compactDisplay`,
`numberingSystem`); `DATETIME` renders ISO-8601 input through the
sealed date patterns, availableFormats skeletons and calendar symbols
(`dateStyle`/`timeStyle`, component options, hour cycles, fractional
seconds, day periods, the UTC zone names). Both replay
`testsuite/semantics/expected/fluent-functions.json` (`cargo test
--test fluent_functions`).

The CLDR locale surfaces follow (one shared pattern: the Ruby reference
generates a byte-exact oracle the crate replays against the sealed
data):

- **segmentation** (rhoella/rhoella#442, #179) — `grapheme_boundaries`,
  `word_boundaries`, `sentence_boundaries`, `line_break_opportunities`
  (Unicode code point offsets) and `segment`: UAX #29 / UAX #14 over
  the sealed CLDR rule chains (`segmentation-rules.json`) and UCD
  18.0.0 property tables (`unicode-properties.json`), with the baked
  locale overrides (el, en-US-POSIX, ja, zh, zh-Hant), behind an
  optional **break-DFA fast path** over the sealed `break-dfa.json`
  tables (L2/26-135 / PRI #555, Unicode 18.0.0; rhoella-cldr 0.2.56):
  the rule interpreter stays the reference and the fallback, the DFA
  answers when the package carries the tables and the output is
  identical — the `ja` word override (rules 13.3/13.4) takes the rule
  engine, and the LB12a guard routes line texts with `BA` before `GL` to
  it too (inert since rhoella-cldr 0.2.56 overrode line rule 12.1 to the
  Unicode 18 final LB12a text; see `docs/segmentation.md`). `cargo test --test segmentation` (the
  281-case oracle); the `src/break_dfa.rs` unit tests replay the UCD
  18.0.0 default break tests against the DFA (grapheme 853/853, word
  1,944/1,944, sentence 512/512, line 19,346/19,346) and a rule-vs-DFA
  differential; the DFA is 3.7× (grapheme) to 9.6× (line) faster than
  the rule engine in a release build (7.6× aggregate). The fixture is
  rhoella-cldr 0.2.56: grapheme rule 9.3 and line rule 12.1 carry the
  Unicode 18.0.0 GB9c (`InCB=Linker InCB=Extend* × InCB=Consonant`) and
  LB12a (`[^SP HY HH] × GL`) revisions as recorded overrides, so the UCD
  18.0.0 break tests pass with no rulings (grapheme 853/853, word
  1,944/1,944, sentence 512/512, line 19,346/19,346); Node `Intl.Segmenter` (ICU 78.3, Unicode 17)
  differs on the three pre-revision cases (094D 0915, 094D 0301 0915,
  094D 200D 0915) by design.
- **transforms** (rhoella/rhoella#445, #470) — `transforms` (the
  380-record catalogue with the `supported` flag), `transform_lookup`
  (CLDR ids, BCP 47 aliases, backward aliases, script short names,
  predefined operations) and `transliterate` (the TR35 rule engine over
  `transforms.json`, **285 of 380 transforms supported** — the common
  script transforms across Cyrillic, Greek, Georgian, Hiragana,
  Katakana, Han, Hangul, Devanagari, Arabic and Hebrew, the Indic and
  Ethiopic Latin transforms, the FONIPA and BGN variants, the ICU width
  builtins and the predefined NFC/NFD/NFKC/NFKD/Lower/Upper/Title/Null/
  Remove operations; the 95 unsupported ones chain to transforms the
  package does not carry). The rule engine evaluates UnicodeSet string
  elements (`{abc}`), `Any-Title` (ICU TitlecaseTransliterator), `\xHH`
  escapes, quoted backslashes and the Fullwidth-Halfwidth ↔
  Halfwidth-Fullwidth special inverse; `cargo test --test transforms`
  (the 137-case oracle, 20 lookups, the 285-id supported list). The
  predefined NFC/NFD/NFKC/NFKD are evaluated over tables pinned to
  **UCD 18.0.0** — `src/nfd_table.rs` generated from the reference's
  `collation_nfd.rb` (UnicodeData.txt), `src/norm_table.rs` generated by
  `tools/gen_norm_table.rb` from the sealed `normalization.json`
  (compatibility decompositions + Full_Composition_Exclusion, the same
  UCD 18.0.0 data the Ruby reference evaluates on every Ractor);
  `cargo test --lib -- norm` replays the vendored UCD
  `NormalizationTest.txt` (Parts 0–5, 20,171 cases).
- **unit conversion** (rhoella/rhoella#445) — `convert_unit`,
  `convert_unit_to_parts` (mixed-unit chains), `convert_unit_to_preferred`
  (the territory unit preferences with the `geq` thresholds) and
  `unit_quantity`: exact rational arithmetic over the sealed
  `unit-conversion.json` factors, offsets and prefixes, the Beaufort
  special scale, and the deprecated unit/usage aliases;
  `cargo test --test unit_conversion` (the 600-case oracle).
- **locale-aware case mapping** (rhoella/rhoella#495, #496) —
  `case_map(text, locale, kind)` with `kind` `upper` / `lower` /
  `title` / `fold`: Unicode 18.0.0 full case mapping over the sealed
  `casing.json` artifact (simple mappings, the unconditional and
  conditional special-casing entries — `Final_Sigma`,
  `After_Soft_Dotted`, `More_Above`, `Before_Dot`, `After_I`,
  `Not_Before_Dot`, the `tr`/`az`/`lt` language entries — and full case
  folding including the Turkic rules; `title` runs over the core's
  UAX #29 word boundaries). No host upcase/lowercase is consulted; an
  unknown kind is an `ArgumentError` message through `FluentError::Argument`;
  `cargo test --test case_map` (the 8,737-case oracle, Unicode 18.0.0).
- **catalog QA, diff and pseudo-localization** (rhoella/rhoella#495,
  #497) — `qa_catalog(source, target, source_locale, target_locale)`
  returns the JSON report `{source, target, findings: [{code, entry,
  attribute, detail, side}], summary: {findings}}` (parser diagnostics;
  missing/extra messages and attributes; variable and term drift;
  identical-to-source; `missing-plural-arm` against the CLDR cardinal
  categories of `target_locale`); `diff_catalog(old, new)` returns
  `{old, new, changes: [{code, entry, attribute, detail}], summary:
  {changes}}`; `pseudo_localize(text)` returns the pseudo-localized
  string. The analysis runs over the engine's own parser and CST
  diagnostics; nothing renders; `cargo test --test catalog_workflow`
  (the 14 QA / 6 diff / 5 pseudo-localization oracle cases).
- **CLDR supplementary register** (rhoella/rhoella#495, #498) —
  `script_metadata(script)`, `territory_info(territory)`,
  `primary_zone(territory)`, `calendar_data(calendar)`,
  `code_mappings(code)`, `language_group(group)` and
  `language_groups(language)`: plain case-sensitive lookups over the
  sealed `script-metadata.json`, `territory-info.json`,
  `primary-zones.json`, `calendar-data.json`, `code-mappings.json` and
  `language-groups.json` artifacts, `None` for unknown codes (no subtag
  ladder, no fallback); `cargo test --test supplementary_register` (the
  1,496-case oracle).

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
`Context` (the state compiled FROM the data — the RBNF rule groups,
the collation comparators and the compiled case-mapping tables; immutable `Arc` objects, cleared whole
whenever the source changes: `set_data_dir`, `load_cldr_data_text`, and
conservatively `set_artifact_text`). `plural_rules::rule_overrides` is
explicit host configuration, not one of the layers.

## Command line (`rhoella`)

The crate ships a standalone `rhoella` executable (`src/bin/rhoella.rs`,
rhoella/rhoella-rs#125) — the Ruby gem's CLI semantics without a Ruby
host, plus a canonical formatter, a catalog stub, catalog QA and diff,
the XLIFF 2.2 round-trip and the ICU MessageFormat 1 → MF2/Fluent
migration:

    cargo install rhoella          # builds the lib and the `rhoella` + `rhoella-lsp` + `rhoella-mcp` binaries

Per-platform binaries (linux x86_64/aarch64 gnu+musl, macOS
x86_64/aarch64, Windows x86_64/aarch64) are attached to every GitHub
Release as `rhoella-<version>-<target>.tar.gz` — carrying `rhoella`,
`rhoella-lsp` and `rhoella-mcp` — with a `.sha256` beside it, the VS Code extension as
`rhoella-lang-<version>.vsix`, the installer scripts `install.sh` and
`install.ps1`, and a combined `SHA256SUMS` (the `cli-binaries`
workflow), so a host without a Rust toolchain can install or unpack
and run:

    rhoella version
    rhoella lint catalog.ftl
    rhoella validate catalog.ftl --locale en --cldr /path/to/rhoella-cldr
    rhoella fmt --check catalog.ftl
    rhoella cldr verify /path/to/rhoella-cldr
    rhoella doctor

| command | behavior |
|---|---|
| `lint FILE...` | parser error records `FILE: TYPE: DESC`, then `lint: N file(s), M error(s)`; exit 0 clean, 1 errors, 2 usage/unreadable file |
| `validate FILE... [--locale LOCALE] [--cldr PATH]` | duplicate ids, undefined message/term/attribute references, `NUMBER(...)` select keys against the sealed CLDR plural categories; exit 0 clean, 1 errors |
| `qa --source FILE --target FILE --source-locale L --target-locale L [--json]` | catalog QA of a target against its source: parser diagnostics, missing/extra messages and attributes, variable and term drift, identical-to-source, plural-arm coverage against the target locale's CLDR cardinal categories; `CODE: ENTRY[.ATTR] (DETAIL)` lines then `qa: N finding(s)`, or `--json` `{source, target, findings, summary}`; exit 0 clean, 1 findings, 2 usage/missing file |
| `diff OLD NEW [--json]` | change records between two catalog versions (`added`, `removed`, `changed-value`, `added`/`removed`/`changed-attribute`, `variable`/`term`/`arm` `added`/`removed`) in the same line format then `diff: N change(s)`, or `--json` `{old, new, changes, summary}`; exit 0 (informational), 2 usage/missing file |
| `fmt [--check] [--stdin] FILE...` | canonical pretty-printing over the CST/AST; `--check` lists the files that would change and exits 1; `--stdin` reads stdin and writes stdout |
| `extract FILE...` | JSON catalog stub: per file, per message — `id`, `attributes`, `variables`, `references` |
| `xliff export FILE [--format ftl\|mf2] [--source-locale L] [--target-locale L] [--out FILE] [--json]` | XLIFF 2.2 document (Core + the Plural, Gender, and Select module `pgs:1.0`) from FTL (default) or MessageFormat 2 source; loss records `FILE: severity [category]: message` and `xliff export: 1 file(s), M loss(es), K error(s)` on stderr |
| `xliff import FILE [--format ftl\|mf2] [--out FILE] [--source] [--json]` | read an XLIFF 2.2 document back into FTL (default) or MF2 source (a segment's `<target>` when present, else `<source>`); `--source` forces `<source>` |
| `migrate icu-mf1 FILE... [--format mf2\|ftl] [--id ID] [--locale LOCALE] [--out FILE] [--json]` | convert ICU MessageFormat 1 messages to MessageFormat 2 (default) or Fluent (FTL); the converted text goes to stdout (or `--out FILE`, with a `# <file>` header per file when given several), loss records `FILE: severity [category]: message` and `migrate: N file(s), M loss(es), K error(s)` go to stderr; exit 0 when every file converted (losses are reported, not failures), 1 when a file could not be parsed or converted (the other files still convert), 2 on a usage error or a missing file |
| `cldr verify [PATH]` / `cldr locales [PATH]` | verify every artifact's seal in the sealed package, or list its locales |
| `doctor [--cldr PATH]` | engine, platform, CLDR package directory and seal status |
| `version`, `help` | `rhoella <version>` / the usage text |

`lint`, `validate`, `qa`, `diff`, `cldr verify`, `cldr locales`, `doctor`, the
`xliff export|import` commands and `migrate icu-mf1` are the same
semantics as the gem's `exe/rhoella` (the Ruby reference CLI): the
error records, message wording, summary lines and exit codes are
identical — `tests/cli.rs` pins them against the gem's
`spec/cli_spec.rb` expectations, and the corpus lint count (168 files,
448 records) matches the reference. `fmt` and `extract` are additions
of the standalone binary. The package resolves through `--cldr PATH`
(then `RHOELLA_CLDR_DATA`), like the library loader.

### Install script

One line downloads the release archive for this OS and architecture,
verifies its published `.sha256` and installs `rhoella`, `rhoella-lsp`
and `rhoella-mcp` into `$HOME/.local/bin` — Linux and macOS:

    curl -fsSL https://raw.githubusercontent.com/rhoella/rhoella-rs/main/install.sh | sh

Windows (x64 and arm64), PowerShell 5.1 or later:

    irm https://raw.githubusercontent.com/rhoella/rhoella-rs/main/install.ps1 | iex

Both scripts are also attached to every release (`install.sh`,
`install.ps1` — listed in `SHA256SUMS` and attested), so they can be
inspected there before running. Options (flags or environment variables):

| flag | environment | default | meaning |
|---|---|---|---|
| `--version VER` | `RHOELLA_VERSION` | latest release | version to install (`0.3.82` or `v0.3.82`) |
| `--dir DIR` | `RHOELLA_INSTALL_DIR` | `$HOME/.local/bin` (`%LOCALAPPDATA%\Programs\rhoella` on Windows) | install directory |
| `--target TARGET` | `RHOELLA_TARGET` | detected from `uname` / the OS architecture | release target override (e.g. `x86_64-unknown-linux-musl`) |
| `--dry-run`, `-n` (PowerShell: `-DryRun`) | — | — | print what would be downloaded and installed, then exit |

`RHOELLA_RELEASE_BASE` overrides the download base (a local directory
path or `file://` URL is accepted) for mirrors and for the hermetic
tests. `tools/test_install.sh` (run under `sh` and `bash`) and
`tools/test_install.ps1` (pwsh) exercise the scripts in the CI
`installer-smoke` job over a fake release layout: target detection
(macOS arm64/x86_64, Linux x86_64/aarch64, musl via `ldd`,
unsupported OS/architecture errors), sha256 verification, extraction
and install, the tampered-archive rejection (`checksum mismatch`) and
`--dry-run`.

### GitHub Action

`action.yml` at the repository root is a composite action that runs the
CLI in a workflow on Linux, macOS and Windows runners:

    - uses: rhoella/rhoella-rs@v0.3.82
      with:
        command: lint
        files: 'locales/**/*.ftl'

    - uses: rhoella/rhoella-rs@v0.3.82
      with:
        command: fmt-check
        files: 'locales/**/*.ftl'

    - uses: rhoella/rhoella-rs@v0.3.82
      with:
        command: validate
        locale: en
        cldr-path: vendor/rhoella-cldr
        files: 'locales/**/*.ftl'

The action resolves the release archive for the runner's OS and
architecture (`rhoella-<version>-<target>.tar.gz` from the GitHub
Release), verifies its `.sha256` against the published checksum,
unpacks `rhoella` to `$RUNNER_TEMP/rhoella-bin` and runs the command.

| input | default | meaning |
|---|---|---|
| `command` | `lint` | `lint`, `validate`, `fmt`, `fmt-check` (`rhoella fmt --check`), `extract` |
| `files` | `**/*.ftl` | space-separated paths or glob patterns (`**/` is recursive), expanded from the workspace root |
| `locale` | — | BCP 47 locale for `validate` |
| `cldr-path` | — | sealed rhoella-cldr package directory for `validate` (`--cldr PATH`) |
| `version` | the action's ref tag, else `latest` | release version to download (`rhoella/rhoella-rs@v0.3.82` → `0.3.82`) |
| `binary` | — | path to an existing `rhoella` binary; skips the download |

The `action-smoke` job in `ci.yml` exercises the action through
`uses: ./` against the published `v0.3.82` archive: `lint`, `fmt-check`
(canonical pass and unformatted fail with its exit code propagated),
`fmt` in place, and `validate` against the sealed CLDR fixture.

### Container image (`ghcr.io/rhoella/rhoella`)

The linux/amd64 release binaries (`rhoella`, `rhoella-lsp`,
`rhoella-mcp`) are published on `debian:bookworm-slim` with
`ca-certificates`, `ENTRYPOINT ["rhoella"]`:

    docker run --rm -v "$PWD:/work" ghcr.io/rhoella/rhoella:0.3.82 lint /work/catalog.ftl
    docker run --rm -v "$PWD:/work" ghcr.io/rhoella/rhoella:0.3.82 validate /work/catalog.ftl --locale en --cldr /work/rhoella-cldr
    docker run --rm ghcr.io/rhoella/rhoella:0.3.82 version

`rhoella-lsp` and `rhoella-mcp` sit beside `rhoella` in
`/usr/local/bin` (`docker run --rm --entrypoint rhoella-lsp …`). The
image is built and pushed by `container.yml` when a Release is
published — tagged `:<version>` and `:latest` — and can be
re-dispatched for an existing tag (`gh workflow run container.yml -f
tag=v0.3.82`); the workflow pulls and smokes the published image. The
image is `linux/amd64` only. The same three binaries install without
Docker through the one-line installer (`install.sh` / `install.ps1`,
above).

### `rhoella fmt`

`rhoella::fmt::format_source` is a semantics-preserving canonicalisation:

* LF line endings, one trailing newline, comment lines trimmed of
  trailing whitespace;
* `id = value` with one space either side of `=`, attributes as
  `    .name = value` at a four-space indent;
* runs of blank lines between entries collapse to one (leading and
  trailing blank lines drop); blank lines inside a value are part of
  its text and stay verbatim;
* placeables `{ $var }`, `{ msg.attr }`, `{ -term(K: v) }`; selects laid
  out multiline with the arms indented four spaces and the default arm
  marked `*`;
* pattern text is never reflowed — continuation-line indentation is
  part of the Fluent value — and literals are re-emitted as `{"..."}`
  with `\\`, `\"` and control characters escaped.

Every formatted message is re-parsed and compared with the original
message tree before it is accepted; a value whose canonical layout
would not re-parse to the same tree keeps the next-line dedent form
(`key =` followed by indented lines) or its original block. Sources
with parse errors are refused with the parser diagnostics
(`cst::diagnostics`) instead of being rewritten. Formatting is
idempotent and the CST round-trip contract (`parse -> print -> parse`)
holds over the whole vendored corpus (`tests/fmt.rs`: 77 error-free
files format, 91 with parse errors are refused with their
diagnostics).

### `rhoella xliff`

`rhoella::xliff` is the Rust port of the XLIFF 2.2 round-trip (Core +
the Plural, Gender, and Select module `pgs:1.0`, rhoella/rhoella#464;
the contract is `docs/xliff.md` in rhoella/rhoella):

    rhoella xliff export catalog.ftl                 # XLIFF 2.2 XML on stdout
    rhoella xliff export message.mf2 --format mf2 --target-locale fr
    rhoella xliff import catalog.xlf --out catalog.ftl
    rhoella xliff import out.xlf --format mf2 --source

One `<unit>` per FTL message value, per attribute (`msg.attr`) and per
term (`-term`); doc comments become `<notes><note appliesTo="source">`;
placeables and MF2 placeholders/markup are inline `<ph id="N"
disp="…"/>` codes. A select with a plain-variable selector maps to
`pgs:switch="<kind>:<var>"` / `<segment pgs:case="<key>">` (nested and
multi-selector selects expand to the tuple form, cap 64 segments);
anything the module cannot express exactly stays an opaque `<ph>` with a
`:note` loss (`select-not-pgs`, `pgs-expansion-cap`,
`select-tuple-mismatch`, `select-repeated-variable`). Import rebuilds
the source from `pgs:switch`/`pgs:case`/`<ph disp>`/`<notes>`,
preferring a segment's `<target>` when present (`--source` reads
`<source>`); the writer, the strict XML reader (no DTDs) and the
mapping tables mirror the Ruby reference byte for byte —
`tests/xliff.rs` replays the committed 26-case corpus against the
reference's exported XML and imported source
(`tests/xliff-corpus.json`, `tests/xliff-golden.json`) and sweeps the
vendored FTL corpus (`export -> import` preserves the canonical sign,
or the file is refused loudly).

### `rhoella migrate icu-mf1`

`rhoella::migrate` is the Rust port of the ICU MessageFormat 1 →
MessageFormat 2 / Fluent migration (rhoella/rhoella#465; the contract
is `docs/icu-mf1-migration.md` in rhoella/rhoella):

    rhoella migrate icu-mf1 count.txt                       # MF2 on stdout
    rhoella migrate icu-mf1 count.txt --format ftl --id count
    rhoella migrate icu-mf1 msg.txt --format ftl --locale de --out msg.ftl
    rhoella migrate icu-mf1 a.txt b.txt --json

The parser accepts ICU argument placeholders (`{name}` / `{0}`),
`number` / `date` / `time` styles and `::skeletons`, `plural` /
`selectordinal` / `select` with arms, `#` and `offset:N`, and ICU
apostrophe quoting; `plural` / `selectordinal` / `select` with unknown
types or styles are carried with the same loss records as the
reference. MF2 output compiles to `.input` / `.local` / `.match` (a
plural `offset:N` becomes a `:offset subtract=N` local and a second
selector; `selectordinal` becomes `number select=ordinal`; nested
selects expand to variant tuples, cap 256 variants — beyond that a
conversion error); FTL output nests `{ $var -> … }` selects directly
with `NUMBER` / `DATETIME` / `SPELLOUT` / `ORDINAL`. `tests/migrate.rs`
replays the committed 59-case corpus against the reference's converted
text, arguments and losses byte for byte (`tests/icu-mf1-corpus.json`,
`tests/icu-mf1-golden.json`), checks the converted messages format to
the corpus's ICU expectations, and pins the CLI contract.

## Language server and editor support (`rhoella-lsp`)

The crate also ships `rhoella-lsp` (`src/bin/rhoella-lsp.rs`, the
`rhoella::lsp` module, rhoella/rhoella-rs#443) — a Language Server
Protocol server for Fluent (FTL) and MessageFormat 2 (MF2) resources,
speaking JSON-RPC over stdin/stdout (`Content-Length` framing) with
only `std` and `serde_json`. `cargo install rhoella` installs it beside
`rhoella`, and the release archives carry it.

| feature | request |
|---|---|
| diagnostics on open/change (parse errors with narrowed ranges, duplicate ids, optional undefined-reference checks, MF2 syntax/data-model errors) | `textDocument/publishDiagnostics` |
| signature + `#` documentation comment of the definition under the cursor | `textDocument/hover` |
| jump from `{ message }`, `{ message.attr }`, `{ -term }`, `{ -term.attr }` to the defining id or attribute | `textDocument/definition` |
| all references across the open documents and the workspace's `.ftl` files | `textDocument/references` |
| rename a message/term id and its references, or a `$variable` within the resource (FTL and MF2 `$variables`) | `textDocument/prepareRename` / `textDocument/rename` |
| the CST outline (messages, terms, attributes); the MF2 outline (declarations and `.match` variants) | `textDocument/documentSymbol` |
| quick fixes: insert/remove the `-` term sigil, comment out a junk line | `textDocument/codeAction` |
| the whole document through `rhoella::fmt::format_source` | `textDocument/formatting` |
| messages, terms, `$variables`, functions, attributes after `id.`, and the built-in functions' named options at a call argument | `textDocument/completion` |
| the active parameter and named option of a built-in function call | `textDocument/signatureHelp` |
| semantic tokens (ids, terms, attributes, variables, functions/keywords, comments, strings, numbers, variant keys) — FTL and MF2 | `textDocument/semanticTokens/full` |
| messages and terms across the open documents and the workspace's `.ftl` files | `workspace/symbol` |

Editor support lives under `editors/`: the tree-sitter grammars
`editors/tree-sitter/tree-sitter-fluent` and `tree-sitter-mf2`
(`grammar.js`, generated parser, `queries/highlights.scm`, corpus
tests), and the VS Code extension `editors/vscode` (`rhoella-lang`:
TextMate grammars, language configurations, and a
`vscode-languageclient` client for `rhoella-lsp`) packaged by
`editors/vscode/package-vsix.sh` — a universal `.vsix` and, with
`--platform <key> --lsp <path>`, a bundled variant carrying the
`rhoella-lsp` binary under `bin/<platform>/` (release archives attach
the universal VSIX plus six per-platform bundles). The protocol
surface, editor setup and known limits are in [`docs/lsp.md`](docs/lsp.md), and
`tests/lsp.rs` drives the real binary over pipes as well as the
server in-process, including a sweep over the FTL corpus.

## Model Context Protocol server (`rhoella-mcp`)

The crate also ships `rhoella-mcp` (`src/bin/rhoella-mcp.rs`, the
`rhoella::mcp` module, rhoella/rhoella-rs#144) — a Model Context
Protocol server for agents and MCP-capable editors, speaking
newline-delimited JSON-RPC 2.0 over stdin/stdout with only `std` and
`serde_json`. It serves both the stateless **2026-07-28** revision
(`server/discover`, per-request `_meta` protocol versions,
`resultType: "complete"`, cacheable `tools/list`) and the classic
`initialize` handshake (2025-11-25 and earlier). `cargo install
rhoella` installs it beside `rhoella` and `rhoella-lsp`; the release
archives carry it too.

| tool | behavior |
|---|---|
| `rhoella_lint` | parser diagnostics of an FTL resource (`source` or `path`) with line, column and byte span |
| `rhoella_validate` | undefined message/term/attribute references, duplicate ids, and NUMBER-select keys against the sealed CLDR plural categories (`locale`, `cldrPath`; one or many resources) |
| `rhoella_format` | canonical formatting through `rhoella::fmt` — returns the formatted text and whether it changed; never writes files |
| `rhoella_extract` | catalog stub: per message its id, attributes, `$variables` and references |
| `rhoella_segment` | UAX #29 grapheme/word/sentence boundaries and UAX #14 line-break opportunities (code point offsets + segments; optional locale override) |
| `rhoella_collate` | UCA compare (`a`/`b`), sort (`strings`), sort key (`key`) with the runtime options (strength, case-first, case-level, numeric, ignore-punctuation) and the locale's CLDR tailoring |
| `rhoella_transliterate` | CLDR transform rules (e.g. `Cyrillic-Latin`, `Hiragana-Latin`) |
| `rhoella_convert_unit` | unit conversion — direct (`value`/`from`/`to`), mixed-unit chain (`to` as a list), preferred unit (`locale`, `usage`), or the quantity of a unit id (`unit`) |
| `rhoella_qa` | QA a translation catalog against its source (`source`, `target`; optional `sourceLocale`, `targetLocale`) — findings `{code, entry, attribute, detail, side}` with the summary, including plural-arm coverage against the target locale's CLDR cardinal categories |
| `rhoella_diff` | diff two Fluent catalog versions (`old`, `new`) — change records `{code, entry, attribute, detail}` with the summary |
| `rhoella_cldr_verify` | verify every seal of a sealed rhoella-cldr package (`path` optional) and report its release and locales |
| `rhoella_conformance` | server/engine version, platform, formats, supported protocol versions, tool list, CLDR package status |

The protocol surface, the tool schemas, the client configuration
(`{"mcpServers": {"rhoella": {"command": "rhoella-mcp"}}}`) and the
known limits are in [`docs/mcp.md`](docs/mcp.md); `tests/mcp.rs` drives
the real binary over pipes and the server in-process against a sealed
CLDR package.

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
(rhoella-rs#114). The bench gate also enforces the cross-engine bar
(rhoella-rs#124) with a paired measurement (`examples/paired.rs`): the
same rows measured interleaved in one process on thread CPU time, the
fastest of fifteen batches per engine (a row beyond the tie band is
re-measured with three times the batches before it can fail); the run
fails when rhoella is slower than fluent-rs beyond its tie band —
1.02× on the nanosecond rows, 1.05× on the two microsecond rows
(parse → bundle 8 messages, cold start). The main-push run
uploads the refreshed `BENCHMARKS` block as the `bench-refresh-push`
artifact.

The scaling bench (`benches/scaling.rs`, rhoella-rs#176) measures parse
→ bundle at 8 / 200 / 2,000 / 20,000 messages and formatting every
message of the 200-message corpus; the `bench` job publishes the
`SCALING` block (`scaling-refresh-<event>.ts`), the paired gate's JSON
report (`paired-<event>.json`) and the counting-allocator report
(`examples/alloc_report.rs`, `alloc-report-<event>.json`), all refreshed
through `tools/bench_refresh.rb`. The `bench-arm64` and `fourway-arm64`
jobs (rhoella-rs#177, push to main and workflow_dispatch only) run the
paired gate, the head-to-head rows and the ICU4X primitive gate on
GitHub's `ubuntu-24.04-arm` runner (`bench-refresh-<event>-arm64`,
`paired-<event>-arm64.json`, `fourway-board-arm64`).

The ICU4X comparison harness (`benches/icu4x/`, `--check` in the
`icu4x` job of `bench.yml`, rhoella-rs#126) compares rhoella against
ICU4X 2.4 (`icu` crate, compiled data) on the four overlapping CLDR
surfaces over fixed corpora: plural categories (304 numbers × 96
locales × cardinal/ordinal), collation order (root + 63 tailorings),
date skeleton output shape (nine expressible skeletons × 96 locales,
field order and field styles), and display names (language, script and
territory codes × 96 locales; ICU4X carries no currency display names).
Every difference must match a documented cause in the harness taxonomy —
an undocumented difference fails the job; the JSON report is uploaded as
the `icu4x-differential` artifact. Results, expected-difference taxonomy
and the observed differences are in
[`docs/icu4x-differential.md`](docs/icu4x-differential.md).

The four-way board (`benches/fourway/`, `benches/fourway/js/`,
`tools/fourway.rb`; the `fourway` job in `bench.yml`) measures rhoella,
fluent-rs, ICU4X 2.4's CLDR formatters (`icu` — ICU4X publishes no
message-formatting runtime), the JS engines (`@fluent/bundle`,
FormatJS `intl-messageformat` and the MF2 `messageformat` 4.x polyfill)
and FormatJS's Rust formatters (`formatjs_icu_messageformat`,
`formatjs_intl`; rhoella-rs#146) on the same sources; every row passes
an identical-output precheck across the engines that render it before
its timings are reported, and the board is uploaded as the
`fourway-board` artifact. The eleven ICU4X primitive rows (plural
category, number format, list format, collation compare, case mapping
upper/lower/Turkic/fold, and grapheme/word/sentence boundaries) are
gated: `ruby tools/fourway.rb --check-primitives` fails the job when
rhoella's ratio to ICU4X exceeds the row's bar (rhoella-rs#143, #174,
#175 — the Context caches and fast paths that close the gap are
described there and in the methodology doc). Methodology, expected differences and the gate list are in
[`docs/benchmarks.md`](docs/benchmarks.md).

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

## Assurance gates

CI runs the gates below beside the test suite (`.github/workflows/ci.yml`,
rhoella/rhoella-rs#127):

| gate | job | what fails it |
|---|---|---|
| testsuite diff | `test` | the vendored `testsuite/` drifts from the pinned rhoella-testsuite ref |
| unit + integration tests | `test` | any `cargo test` failure, including the cross-leg surface parity test (`tests/surface_parity.rs`) |
| corpus fuzzing | `fuzz` | a fuzz target crashes or times out over its seed corpus |
| Miri | `miri` | undefined behaviour in the pure core subset — `nfd::tests`, the plural-rule decimal parse and the in-memory sealed-package seam, run with `-Zmiri-disable-isolation`; the mmap readers and fixture loads are outside the subset (Miri does not execute mmap) |
| sanitizers | `sanitizers` | ASan (every fuzz target, 20 s each) or TSan (the thread-shared `fluent_bundle`, `mf2`, `cst` targets, 15 s each) finding |
| mutation testing | `mutants` | a missed mutant in `src/nfd.rs` — the pinned module set (`.cargo/mutants.toml`), mutated and run against the module's unit tests; `tools/mutation_gate.py` reads the cargo-mutants report and fails on missed mutants or failed builds (a timeout counts as caught: the mutation hangs the tests) |
| supply chain | `deny` | a RUSTSEC advisory (the dev-only `unsafe-libyaml` advisory is the one recorded exception), a license outside `deny.toml`'s allowlist, a wildcard dependency, or an unknown registry/source |
| vetting | `vet` | a dependency version not covered by `supply-chain/config.toml`'s exemptions baseline or an audit in `supply-chain/audits.toml` (cargo-vet; a new or upgraded crate needs `cargo vet regenerate exemptions` committed, or an audit) |
| ClusterFuzzLite | `ClusterFuzzLite` (`clusterfuzzlite.yml`) | the ClusterFuzzLite code-change fuzz run (the `.clusterfuzzlite/` rust integration: the five cargo-fuzz targets built in the official builder image, address sanitizer, 120 s) finding a crash on a PR that touches `src/`, `fuzz/` or the integration |
| reproducible build | `repro` | the `rhoella` release binary built twice in clean target directories with the canonical reproducible environment (`SOURCE_DATE_EPOCH`, `RUSTFLAGS` path remapping) not byte-identical (`tools/repro_check.sh`) |
| surface parity | `test` + leg suites | a public surface missing from `testsuite/surfaces.json`'s column for a leg, or a surface the matrix claims the leg no longer exports |
| ICU4X differential (`bench.yml`) | `icu4x` | an undocumented difference from ICU4X 2.4 on plural categories, collation order, date skeleton shape or display names (`--check`; every difference must match a documented cause in `docs/icu4x-differential.md`) |
| ICU4X primitive ratios (`bench.yml`) | `fourway` | rhoella / ICU4X above the row's bar on plural category (13×), number format (4×), list format (4×) or collation compare (5×) — `ruby tools/fourway.rb --check-primitives` (rhoella-rs#143) |

The surface-parity matrix (`testsuite/surfaces.json`, shipped in the
rhoella-testsuite snapshot) records every public surface per leg
(ruby, rust, ts, python, wasm); it is generated by
`rhoella/tools/surface_manifest.rb`, and every leg diffs its extracted
surface against its column (`tests/surface_parity.rs` here;
`rhoella/tools/check_surface_parity.rb`, `test_surface_parity.ts`,
`test_surface_parity.py` in the other legs). A surface present in three
or more of the four main legs is required in all four.

The release workflow (`release.yml`) runs `cargo deny check` and attaches
a CycloneDX SBOM (`cargo cyclonedx`) to the version's GitHub Release
before the crates.io publish; `cli-binaries.yml` attaches the
per-platform CLI archives. `supply-chain/` is the cargo-vet store
(`config.toml`: the 98-crate exemptions baseline — every current
dependency, rhoella itself first-party; `audits.toml`: audits).
`.clusterfuzzlite/` integrates the `fuzz/` targets with ClusterFuzzLite
(rust; address sanitizer) and `.github/workflows/clusterfuzzlite.yml`
runs them in code-change mode on engine/fuzz PRs; applying the project
to OSS-Fuzz proper (long-running batch fuzzing on Google's
infrastructure) remains a maintainer step. The release archives are
reproducible (below).

## Security and supply chain

Report vulnerabilities privately through GitHub's private vulnerability
reporting — see [SECURITY.md](SECURITY.md).

The `.crate` published to crates.io and the CycloneDX SBOM are attested
with SLSA build provenance (`actions/attest-build-provenance` in
`.github/workflows/release.yml`), and the release archives, the VS Code
extension VSIX, the installer scripts (`install.sh`, `install.ps1`) and
the combined `SHA256SUMS` are attested in
`.github/workflows/cli-binaries.yml`. Verify a downloaded file with:

    gh attestation verify rhoella-<version>.crate --repo rhoella/rhoella-rs
    gh attestation verify rhoella-<version>-<target>.tar.gz --repo rhoella/rhoella-rs

crates.io releases use Trusted Publishing (OIDC — no long-lived publish
token). `.github/workflows/scorecard.yml` runs OpenSSF Scorecard weekly
and publishes the result to the Scorecard API (badge above). The
optional CLDR data package (`rhoella-cldr`) checksum-verifies every
artifact against its sealed manifest; the core needs no ICU at runtime.

### Reproducible builds

The release binaries are built with the canonical reproducible
environment (`cli-binaries.yml`): `SOURCE_DATE_EPOCH` is the tagged
commit's timestamp and `RUSTFLAGS` remaps the workspace and cargo-home
paths (`--remap-path-prefix=<workspace>=/rhoella`,
`--remap-path-prefix=<cargo home>=/cargo`). Two clean builds of
`--release --bin rhoella` with that environment are byte-identical —
`tools/repro_check.sh` builds twice into fresh target directories and
compares the sha256 (the CI `repro` job runs it; it passes on
ubuntu-latest and macOS arm64). The release `.tar.gz` archives are made
deterministic per target: fixed mtimes (1970-01-01 UTC), sorted member
list, uid/gid 0, `ustar` format and `gzip -n` (GNU tar on Linux and
Windows Git Bash, bsdtar on macOS with the same normalization). Cross-
platform bit equality of the binaries themselves is not claimed (each
target's toolchain/linker decides its bytes); the archive *contents* are
deterministic for a given target.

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
PR (the `fuzz` job in `ci.yml`). `.clusterfuzzlite/` (project.yaml,
Dockerfile on the official `base-builder-rust` image, build.sh) is the
ClusterFuzzLite integration — `.github/workflows/clusterfuzzlite.yml`
fuzzes in code-change mode with the address sanitizer over the same
targets and seed corpora (`collation` and `rbnf` read the sealed CLDR
fixture in `tests/cldr-data`). The `fuzz/` crate is `publish = false`
and excluded from the published package.
