# Segmentation — the break-DFA fast path

The segmentation surfaces (`grapheme_boundaries`, `word_boundaries`,
`sentence_boundaries`, `line_break_opportunities`, `segment`;
rhoella/rhoella#442) evaluate UAX #29 grapheme clusters, words and
sentences and UAX #14 line-break opportunities. Two engines answer
them, with identical outputs:

1. **The rule interpreter** (`src/segmentation.rs`) — the CLDR 49.1
   rule chains of `segmentation-rules.json` over the UCD 18.0.0 property
   tables of `unicode-properties.json` (the Ruby reference's semantics:
   numeric rule order, the ignore/remap rules, textual variable
   inheritance, the locale overrides el, en-US-POSIX, ja, zh, zh-Hant).
   It stays the reference and the fallback.
2. **The break-DFA fast path** (`src/break_dfa.rs`) — the Unicode
   deterministic-finite-automaton tables for the four kinds, sealed in
   `break-dfa.json` (rhoella-cldr 0.2.56; L2/26-135, *Finite automata
   for line breaking and segmentation*, and the PRI #555 Unicode 18.0.0
   review data files — see rhoella-cldr's `docs/break-dfa.md`).

The DFA answers when the package carries `break-dfa.json` and the
result is provably the same as the rule engine's; otherwise the rule
engine answers. A compiled matcher is cached in the Context layer per
(break kind, resolved locale override key) and cleared with the data
source.

## The algorithm

`Get_Breaks` (L2/26-135 §9.3.2): from a break position, start at state
`START` and read symbols; a state accepting `Yes` records the position;
a state carrying a lookahead name records the position under that
name; a state accepting a lookahead whose position was recorded breaks
there; a missing transition falls back to the last accepting position.
At the end of the text the symbol is the `eot_symbol` (the symbol
carrying the string `"eot"`). The boundary offsets are Unicode code
point indices — the same convention as the rule engine (UAX #29 kinds
carry the implicit start `0`; line opportunities exclude `0` and end
with the text length).

The symbol partition (every code point in exactly one symbol) is
compiled from the symbols' UnicodeSet definitions over
`unicode-properties.json`: `[...]` sets (`&`, `-`, ranges, nesting),
`\p{...}` / `\P{...}`, the ICU-style `[:...:]` classes (`[:Hiragana:]`,
`[:LineBreak = Complex_Context:]`, `[:lb=HH:]`) under UAX #44 loose
matching of property and value names, `\uXXXX` / `\UXXXXXXXX` escapes,
the `\N{SEMICOLON}` / `\N{GREEK QUESTION MARK}` names of the Greek
sentence tailoring, and `{...}` string elements (the `eot` marker and
the line shadow symbols).

**Dictionary symbols** (the `Complex_Context` scripts, Hiragana/Han
word symbols, Katakana) move to their non-dictionary `fallback` symbol
(§9.3.4's rule for implementations without dictionary-based breaking),
which is the rule engine's behaviour. The tables' dictionary-symbol
transitions would otherwise add dictionary break opportunities.

## The locale overrides as tailorings

A CLDR locale override is applied as a DFA tailoring (a character →
symbol remapping) where one is expressible:

| kind / locale override | CLDR rule override | DFA tailoring |
|---|---|---|
| line `ja`, `zh`, `zh-Hant` | `$ID` gains `$CJ`, `$NS` loses `$CJ` | `tailorings.line.normal`: `\p{lb=CJ}` → `あ` (the `ID_EastAsian` symbol) |
| sentence `el` | `$STerm` gains `;` and `;` (U+003B, U+037E) | `tailorings.sentence.el`: `[\N{SEMICOLON} \N{GREEK QUESTION MARK}]` → `[?]` |
| word `en-US-POSIX` | `.` moves from `$MidNumLet` to `$MidNum` | `[.]` → `[,]` (the `MidNum` symbol) |
| word `ja` | rules 13.3/13.4: `$Hiragana × $Hiragana`, `$Ideographic × $Ideographic` | **none expressible** — the rule engine answers |

The tailoring's `to` is the single element of the UnicodeSet: a string
naming a shadow symbol, or a code point whose symbol definition (the
untailored partition) holds it.

## The LB12a guard (inert since rhoella-cldr 0.2.56)

The PRI #555 tables carry the Unicode 18 final rule LB12a
([187-C46]: no break between `BA` and `GL` — they pass the UCD 18.0.0
`LineBreakTest.txt` 19,346/19,346). When the fast path was written the
baked CLDR 49.1 line rule 12.1 still broke after `BA` before `GL`
(`[^SP BA HY HH] × GL`), so a **line** text containing a
`Line_Break=BA` character (possibly followed by its attached `CM`/`ZWJ`
run) immediately before a `Line_Break=GL` character is handed to the
rule engine (a symbol-stream scan over the same symbols the DFA reads;
other texts — including BA not before GL, and other kinds — stay on the
DFA).

rhoella-cldr **0.2.56** now bakes the Unicode 18 final text as a
recorded override (`bake_segmentation_rules.rb`: line rule 12.1 →
`[^ $SP $HY $HH] × $GL`, the GB9c override's precedent). The rule
engine and the DFA agree on `BA` before `GL`, so the guard is **inert**
— it only routes those texts to the rule engine, which returns the
identical boundaries — and the UCD 18.0.0 break tests pass with 0
ruled on both engines (22,655 cases).

## Reference, fallback and verification

A package without `break-dfa.json` (rhoella-cldr ≤ 0.2.54) uses the
rule engine exactly as before; an absent package is the same loud
`CldrError`.

Tests (`cargo test --lib -- break_dfa`; the fixture is rhoella-cldr
0.2.56):

- **UCD 18.0.0 break tests against the unguarded DFA**
  (`tests/ucd-18.0.0/`, vendored verbatim with their sha256s):
  grapheme 853/853, word 1,944/1,944, sentence 512/512, line
  19,346/19,346 — no ruling.
- **Rule engine vs DFA differential**: the 281-case segmentation
  oracle, the four UCD test files, and a deterministic generated corpus
  over a representative alphabet (every break-class value, the
  Complex_Context scripts, Hangul, emoji, BA/GL/CM/ZWJ edge shapes):
  wherever the DFA answers, its boundaries equal the rule engine's;
  the guard trips only for line texts with BA-before-GL; the word `ja`
  override takes the rule engine.
- **Integration**: `cargo test --test segmentation` replays the
  281-case oracle through the public surfaces (now the DFA path).

## Performance

The micro-bench (`the_dfa_is_at_least_three_times_faster_than_the_rule_engine`,
thread CPU time, best of 7 interleaved batches of 2 iterations) over
the corpus above — the UCD break tests joined with the generated edge
corpus, repeated per kind:

| kind | corpus | release: DFA / rule | release ratio | debug: DFA / rule | debug ratio |
|---|---:|---|---:|---|---:|
| grapheme | 24,392 chars | 0.540 / 2.016 ms | 3.7× | 5.9 / 13.4 ms | 2.2× |
| word | 23,048 chars | 0.456 / 2.708 ms | 5.9× | 5.4 / 16.8 ms | 2.7–3.2× |
| sentence | 21,616 chars | 0.446 / 3.088 ms | 6.9× | 4.6 / 18.4 ms | 3.7–4.2× |
| line | 82,958 chars | 1.567 / 15.115 ms | 9.6× | 21 / 86 ms | 3.8–4.2× |
| **aggregate** | | | **7.6×** | | **3.5–3.7×** |

The local CI benchmark (`cargo test`, the debug profile under
`debug_assertions`) gates on the aggregate ≥ 2.5× and per kind on
1.5× (grapheme — its measured debug ratio is ≈ 2×) and 2× (word,
sentence, line); the floors carry headroom so a loaded runner does not
fail the gate (the earlier aggregate ≥ 3× / every kind ≥ 2× floors sat
at the measured grapheme ratio and flaked on the main-push runner).
The release table is the honest measure of the shipped fast path.
(Micro-benchmarks on a shared host vary — the gate uses thread CPU
time and the best of interleaved batches; absolute milliseconds moved
±30% between runs, the ratios held.)
