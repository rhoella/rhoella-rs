# tree-sitter grammars for Fluent and MessageFormat 2

Two standalone tree-sitter grammars (rhoella/rhoella-rs#443):

| Directory | Language | Scope | File types |
|---|---|---|---|
| `tree-sitter-fluent` | Fluent (FTL), the localization format of the rhoella engine | `source.fluent` | `.ftl` |
| `tree-sitter-mf2` | MessageFormat 2 (MF2) | `source.mf2` | `.mf2` |

Each holds `grammar.js`, the generated `src/` (`parser.c`, `grammar.json`, `node-types.json`,
`tree_sitter/*.h`), `queries/highlights.scm`, `test/corpus/*.txt` and `tree-sitter.json`.
Node names and capture names follow the Semalume Fluent and MF2 scope bindings
(`languages/fluent/fluent.smls` and `languages/mf2/mf2.smls` in semalume/grammars): comments
are `@comment`, message and term ids `@constant`, attributes and option names `@property`,
variables `@variable`, functions `@function` (`@function.builtin` for upper-case `NUMBER`-style names),
literals `@string` / `@number` / `@string.escape`, declaration keywords `@keyword`, and
punctuation `@punctuation.*`.

## Fluent grammar sketch

The grammar is line-structured: newlines are not extras; a line break followed by indentation
(`/\r?\n[ \t]+/`) is a continuation, an attribute line starts `/\r?\n[ \t]+\./`, and select
variants follow `->` on new lines (`[key]`, `*[key]`, numeric keys). Placeables are ordinary
nested `{ … }` expressions, so nested placeables and selects inside variants need no special
case. GLR conflicts (`variant`, `default_variant`, `pattern`, `variant_list`) let the lexer's
variant markers and attribute dots win over continuation text.

Not covered: continuation text lines that start with `.` (they lex as attribute starts, as
Fluent's attribute lines do), blank lines inside a multi-line pattern before a continuation,
and the legacy syntax that upstream's `# ERROR` / `# JUNK` fixtures exercise (those inputs
produce ERROR nodes, which is the intended highlighting).

## MessageFormat 2 grammar sketch

MF2 whitespace (including newlines and U+3000) is an extra. A document is a complex message
(`.input` / `.local` declarations then a `{{ … }}` body or a `.match` with selectors and
variants), a quoted message (`{{ … }}`), or a simple message (text, expressions, escapes). The
declaration keywords carry a lexical precedence over the text token so `.input {…}` is a
declaration and not text plus an expression; `complex_message` has higher dynamic precedence
than `simple_message` for the ambiguous inputs. Numbers and unquoted literals are one token
(`unquoted_literal`, matching the engine's name-character runs) — the highlights query marks
the numeric ones `@number` with a `#match?` predicate.

Not covered: bidi control characters (the engine treats them as ignorable) and non-ASCII
identifier characters (the engine's name-start ranges beyond ASCII).

## Checking

```sh
npx --yes tree-sitter-cli@0.27.3 generate editors/tree-sitter/tree-sitter-fluent/grammar.js
npx --yes tree-sitter-cli@0.27.3 generate editors/tree-sitter/tree-sitter-mf2/grammar.js
git diff --exit-code -- editors/tree-sitter          # the committed parser is up to date
npx --yes tree-sitter-cli@0.27.3 test -p editors/tree-sitter/tree-sitter-fluent
npx --yes tree-sitter-cli@0.27.3 test -p editors/tree-sitter/tree-sitter-mf2
```

`tree-sitter test -u` rewrites the expected trees in `test/corpus/*.txt` when the grammar
changes; review the diff before committing.
