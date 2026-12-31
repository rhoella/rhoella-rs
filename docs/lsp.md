# Editor support: the `rhoella-lsp` language server

`rhoella-lsp` is the Rhoella Language Server Protocol server for Fluent (FTL) and
MessageFormat 2 (MF2) resources (rhoella/rhoella-rs#443). It is built from the Rust core —
`rhoella::cst` (the lossless, span-carrying syntax tree and its diagnostics), `rhoella::fmt` (the
canonical formatter) and `rhoella::mf2` (the MF2 parser) — and uses only `std` and `serde_json`:
no runtime, no TLS, no network.

This directory also holds the editor grammars:

- `editors/tree-sitter/tree-sitter-fluent` and `editors/tree-sitter/tree-sitter-mf2` — tree-sitter
  grammars with `queries/highlights.scm` and corpus tests.
- `editors/vscode` — the Visual Studio Code extension (`rhoella-lang`): the two TextMate grammars,
  language configurations (brackets, comments, folding, indentation), and a
  `vscode-languageclient` client that launches `rhoella-lsp`.

## Installing

```sh
cargo install rhoella          # installs `rhoella` and `rhoella-lsp`
```

Release archives (`rhoella-<version>-<target>.tar.gz` from the
[rhoella-rs releases](https://github.com/rhoella/rhoella-rs/releases)) carry both `rhoella` and
`rhoella-lsp`; put the directory on `PATH`. Each release also attaches the VS Code extension as a
universal `rhoella-lang-<version>.vsix` plus six per-platform bundles
`rhoella-lang-<version>-<platform>.vsix` (`linux-x64`, `linux-arm64`, `darwin-x64`,
`darwin-arm64`, `win32-x64`, `win32-arm64`) that carry the `rhoella-lsp` binary under
`bin/<platform>/` — the location the extension resolves before `PATH` (see *Editors*).

```sh
rhoella-lsp --help
rhoella-lsp --version
```

## Transport and lifecycle

The server speaks JSON-RPC 2.0 over stdin/stdout with `Content-Length` framing — the transport
every editor's LSP client uses, including on Windows, where the client spawns the server with
piped stdio. `--stdio` is the default and is accepted for clients that pass it.

- `initialize` → capabilities (see below), `serverInfo` `rhoella-lsp <version>`. The first
  workspace folder, `rootUri` or `rootPath` is the workspace root used for cross-file queries
  when it is a `file:` URI.
  `initializationOptions: { "checkReferences": true }` turns on the undefined-reference
  diagnostics (off by default, see *Diagnostics*).
- `initialized` — no-op.
- `shutdown` → `null`; `exit` → the process exits 0 after `shutdown`, 1 without it.
- Requests before `initialize` fail with `-32002` (`ServerNotInitialized`); a second `initialize`,
  or any request after `shutdown`, fails with `-32600`; an unknown method with `-32601`; malformed
  params with `-32602`; a rename that is refused with `-32803` (`RequestFailed`).
- Notifications before `initialize` (other than `exit`) are dropped.

## Capabilities and requests

| Capability | Value |
|---|---|
| `positionEncoding` | `utf-16` (columns are UTF-16 code units; lines end at `\n`, `\r\n` or `\r`) |
| `textDocumentSync` | `{ openClose: true, change: 2 }` — incremental sync (a change without a range replaces the document) |
| `hoverProvider` | `true` |
| `definitionProvider` | `true` |
| `referencesProvider` | `true` |
| `renameProvider` | `{ prepareProvider: true }` |
| `documentSymbolProvider` | `true` |
| `codeActionProvider` | `{ codeActionKinds: ["quickfix"] }` |
| `documentFormattingProvider` | `true` |
| `completionProvider` | `{ triggerCharacters: [".", "$", "-", "(", ",", ":"], resolveProvider: false }` |
| `signatureHelpProvider` | `{ triggerCharacters: ["(", ",", ":"] }` |
| `semanticTokensProvider` | `{ legend: { tokenTypes: ["function","enumMember","property","variable","keyword","comment","string","number"], tokenModifiers: [] }, full: true }` |
| `workspaceSymbolProvider` | `true` |

### Diagnostics — `textDocument/publishDiagnostics`

Published after `didOpen`, every `didChange` (with the document version) and cleared by
`didClose`. Each diagnostic has `source: "rhoella"`, `severity`, `code` and `message`.

For FTL documents (`.ftl`, language id `fluent` or `ftl`):

- `code: "parser"`, severity 1 — the records of `rhoella::cst::diagnostics` (junk lines,
  `broken value on <id>`, `broken attribute .<attr> on <id>`, `no value on <id>`,
  `no attribute value on <id>`, …). The parser reports a message-block error with the whole
  block's span; the server narrows the range to the id or attribute name the message names
  (`broken value on x` underlines `x`), and junk lines keep their line's span without the line
  break.
- `code: "duplicate-id"`, severity 2 — a message or term id defined twice in the resource
  (the check `rhoella validate` runs); the range is the second definition's id.
- With `initializationOptions.checkReferences` (or `rhoella.lsp.checkReferences` in VS Code),
  the cross-reference checks of `rhoella validate` as severity-2 warnings:
  `undefined-message`, `undefined-term`, `undefined-attribute` (`message "x" has no attribute .y`).
  They are opt-in because a single resource opened without a workspace root cannot see the
  definitions in its sibling files.

For MF2 documents (`.mf2`, language id `mf2` or `messageformat2`): `code: "mf2-syntax"` for a
syntax error from `rhoella::mf2::parse`, `code: "mf2-data-model"` for a data-model error
(`duplicate-declaration`, `missing-fallback-variant`, …). MF2 errors carry no offsets, so the
diagnostic's range covers the whole document.

### Hover — `textDocument/hover`

The symbol under the cursor:

- A message or term definition, or a reference to one (`{ msg }`, `{ -term }`): a `fluent` code
  block with the signature — the header line and each attribute's first line — then
  `**message** \`id\`` or `**term** \`-id\`` and the documentation comment: the contiguous `#`
  comment lines directly above the definition (comment markers stripped).
- An attribute reference (`{ msg.attr }`, `{ -term.attr }`): the attribute's signature
  (`.attr = …`), `**attribute** \`.attr\` of message \`msg\``, and the entry's comment.
- A variable (`{ $var }`): `**variable** \`$var\``.
- A function call: the built-ins `NUMBER`, `SPELLOUT`, `ORDINAL`, `LIST` get a one-line summary;
  any other name is described as a host-registered function.

Resolution looks in the current document first, then the other open documents, then the
workspace's `.ftl` files. The response's `range` is the hovered token in the requesting
document. Nothing under the cursor, or a reference that resolves to nothing: `null`.

### Definition — `textDocument/definition`

From a reference to the defining location: `{ msg }` and `{ msg.attr }` → the message's id;
`{ -term }` and `{ -term.attr }` → the term's id; the `.attr` part → the attribute's name on its
definition line. On a definition id or attribute name, the definition itself. Returns an array
of `Location`s (several when the id is duplicated), or `null` when the symbol has no definition
(variables, functions, unresolved references).

### References — `textDocument/references`

Every reference to the message, term or attribute under the cursor, across the scope (below),
plus the declaration when `context.includeDeclaration` is set. A variable's references are its
uses in the current resource (variables are supplied by the host per message).

### Rename — `textDocument/prepareRename` / `textDocument/rename`

- A message id: the definition(s) and every `{ id }` / `{ id.attr }` reference in the scope.
- A term id: the same for `-id`; a new name may be given with or without the `-` sigil (it is
  normalised to `-name`).
- A `$variable`: every use in the current resource; the edits replace the name after `$`.
- Attribute accessors and function names are not renameable (`prepareRename` returns `null`).

`prepareRename` returns the token's range and placeholder. The new name must be a valid
identifier (`[A-Za-z][A-Za-z0-9_-]*`); a message id cannot start with `-`; renaming onto an id
that is already defined in the scope is refused with `-32803` and a message naming the file.

In MF2 documents, `$variables` are renameable within the resource: `prepareRename` returns the
name's range (without `$`) and the placeholder; `rename` replaces every occurrence of the
variable (declarations, selectors and placeholder references) with the new name (a leading `$` is
accepted and stripped); an invalid name is refused with `-32803`, an unchanged name returns
`null`.

### Document symbols — `textDocument/documentSymbol`

For FTL: the CST outline — one `DocumentSymbol` per message (`kind: 12`, Function) or term
(`kind: 14`, Constant, `detail: "term"`) with the entry's range and the id as
`selectionRange`; the attributes are children (`kind: 8`, Field) with the attribute's range and
name as `selectionRange`.

For MF2: one symbol per `.input` / `.local` declaration — named `$variable` (`kind: 13`,
Variable), `detail: "input"` or `"local"`, with the declaration line's range and the `$variable`
as `selectionRange` — and one `.match` symbol (`kind: 20`, Key, `detail: "match"`) whose children
are the variant keys (`kind: 22`, EnumMember; `*` for the catch-all). A resource with no
declarations and no `.match` has an empty outline.

### Completion — `textDocument/completion`

Completion items carry a `textEdit` replacing the token under the cursor (the sigil included
where one is typed), so the client filters on what has been typed. The items depend on where the
cursor is inside a placeable:

- **A reference position** (`{ |`, `{ gr|`): every message (`kind: 12`, `detail: "message"`, the
  `#` documentation comment as `documentation`) and term (`kind: 21`, `detail: "term"`, label
  `-name`) in scope, the five built-in functions (`NUMBER`, `DATETIME`, `SPELLOUT`, `ORDINAL`,
  `LIST`; `kind: 3`, `detail: "built-in function"`), and the `$variables` used in the current
  document and the other open documents (`kind: 6`).
- **After `$`** (`{ $|`): the variable names only.
- **After `-`** (`{ -|`): the terms only.
- **After `id.`** (`{ msg.|`): the attributes of `id` (`kind: 5`, `detail: "attribute"`), with
  `id` resolved in the scope.
- **At the start of a function call argument** (`{ NUMBER($n, |`): the function's named options
  (`kind: 10`, `detail: "option"`), the edit inserting `name: `; the option table is the one the
  reference implements (NUMBER: `locale`, `minimumIntegerDigits`, `minimumFractionDigits`,
  `maximumFractionDigits`, `minimumSignificantDigits`, `maximumSignificantDigits`, `useGrouping`,
  `signDisplay`, `style`, `currency`, `currencyDisplay`, `unit`, `unitDisplay`, `notation`,
  `compactDisplay`, `numberingSystem`; DATETIME: `locale`, `dateStyle`, `timeStyle`, `weekday`,
  `era`, `year`, `month`, `day`, `hour`, `minute`, `second`, `fractionalSecondDigits`,
  `dayPeriod`, `hour12`, `hourCycle`, `timeZoneName`, `timeZone`; SPELLOUT/ORDINAL: `locale`,
  `ruleset`; LIST: `locale`, `conj`, `style`). An unknown function has no option items.
- **Inside a string literal or outside a placeable**: no items.

For MF2 documents, after `$` the resource's variables are offered.

### Signature help — `textDocument/signatureHelp`

Inside a built-in function call, one signature per function — `NUMBER(value, locale:,
minimumIntegerDigits:, …)` with a parameter per named option — the function's summary as
documentation, and `activeParameter` tracking the comma-separated argument under the cursor: the
value argument is 0, each named argument (`style: "percent"`) highlights its own option, and a
plain argument past the first is the next option in order. A call to a host-registered function
(no known signature) or a cursor outside any argument list returns `null`.

### Semantic tokens — `textDocument/semanticTokens/full`

The legend is fixed (`initialize`): `function`, `enumMember`, `property`, `variable`, `keyword`,
`comment`, `string`, `number` — no modifiers. Tokens are UTF-16, single-line, sorted and
non-overlapping. For FTL: message ids and references → `function`; term ids and references →
`enumMember`; attribute names and accessors → `property`; `$variables` (with the `$`) →
`variable`; function names → `keyword`; each `#` comment line → `comment`; string literals →
`string`; number literals and numeric variant keys → `number`; non-numeric variant keys →
`enumMember`. For MF2: `.input` / `.local` / `.match` and `:function` names → `keyword`;
`$variables` → `variable`; markup names → `property`; quoted literals → `string`; variant keys →
`enumMember` (numeric keys → `number`); number literals → `number`. Only `full` requests are
served (no delta or range requests).

### Code actions — `textDocument/codeAction` (`quickfix`)

- **Insert the term sigil** — a `{ name }` reference that names no message in the scope but
  whose term `-name` is defined: replaces `name` with `-name`.
- **Remove the term sigil** — a `{ -name }` that names no term but whose message `name` is
  defined: replaces `-name` with `name`.
- **Comment out the junk line** — a junk line overlapping the request range: inserts `# ` at the
  line start.

A diagnostic from the request's `context.diagnostics` whose range equals the fixed token or
junk line is attached to the action. `context.only`, when given, must allow `quickfix`.

### Formatting — `textDocument/formatting`

The whole document through `rhoella::fmt::format_source` (the `rhoella fmt` canonical form):
one edit replacing the document, or `[]` when it is already canonical, or `null` when the
source has parse errors (the formatter refuses it) or when the document is MF2 (MF2 has no
canonical formatter in the core, so no MF2 formatting is offered). `options` and
range formatting are not used.

### Workspace symbols — `workspace/symbol`

Every message and term id across the workspace scope (the open documents, then the `.ftl` files
under the workspace root), as `SymbolInformation` records: `name` (terms keep their `-`),
`kind` 12 (Function, messages) or 14 (Constant, terms), `location` at the id, and
`containerName` the file name. `query` is a case-insensitive substring filter (empty matches
everything). At most 1000 symbols are returned. The scope is the same `MAX_WORKSPACE_FILES`
scan definition and references use; MF2 files contribute no symbols.

### Workspace scope

Definition, references, rename, hover resolution and the reference check see the current
document first, then the other open documents (by URI), then the `.ftl` files under the
workspace root that are not open in the editor (an open file shadows its disk copy). The disk
scan skips dot-directories, `node_modules` and `target`, symlinks, files over 1 MiB, and stops
after 2000 files; it runs per request (no cache).

## Known limits

- Completion is syntactic: it offers the scope's ids, variables, functions and the function's
  named options, not type-filtered values; variable names come from the current document and
  the other open documents (there is no variable declaration in FTL).
- Signature help covers the five built-in functions only (a host-registered function has no
  signature to show).
- Semantic tokens: full document only, no delta/range requests, no modifiers; a comment is one
  token per line.
- Only the first workspace folder is used (`workspaceFolders[0]`, else `rootUri`, else
  `rootPath`).
- A document's changes are analysed on every `didChange` (the CST parse of one resource).
- MF2: diagnostics cover the document (the MF2 error type has no offsets); the outline,
  `$variable` rename, semantic tokens and the `$variable` completion are provided, while hover,
  definition, references, code actions and formatting are not (MF2 has no canonical formatter
  in the core).
- Rename is limited to message/term ids and `$variables` (FTL) and `$variables` (MF2);
  attributes, functions and named arguments are not renameable. References to a variable in
  other resources are not tied together.
- Windows named pipes are not opened directly: clients use the child process's stdio pipes,
  which is what VS Code and the other LSP clients do on Windows.

## Editors

### VS Code (and VS Code forks)

The extension is in `editors/vscode`:

```sh
cd editors/vscode
npm ci
bash package-vsix.sh                 # dist/rhoella-lang-<version>.vsix (universal)
# or a per-platform bundle carrying rhoella-lsp under bin/<platform>/:
bash package-vsix.sh <version> --platform darwin-arm64 --lsp /path/to/rhoella-lsp
code --install-extension dist/rhoella-lang-<version>.vsix
```

Platform keys are VS Code's `process.platform-process.arch`: `linux-x64`, `linux-arm64`,
`darwin-x64`, `darwin-arm64`, `win32-x64`, `win32-arm64`. Each release attaches the universal
VSIX and the six bundled variants (`rhoella-lang-<version>-<platform>.vsix`, built by the
`vsix` job of `cli-binaries.yml` from the release archives' `rhoella-lsp`); a bundled variant
starts its own server without `rhoella-lsp` on `PATH`.

It contributes the `fluent` (`.ftl`) and `mf2` (`.mf2`) languages with their TextMate grammars
and language configurations (bracket pairs, auto-closing, `#` comments in FTL, folding markers
`#region` / `#endregion` and indentation rules), and starts `rhoella-lsp --stdio` through
`vscode-languageclient`.

| Setting | Default | Meaning |
|---|---|---|
| `rhoella.lsp.path` | `""` | Path to the `rhoella-lsp` executable. Empty: a binary bundled under `bin/<platform>-<arch>/` if present, otherwise `rhoella-lsp` on `PATH`. |
| `rhoella.lsp.checkReferences` | `false` | Report undefined message/term/attribute references as warnings. |

**Rhoella: Restart Language Server** restarts the client (also done automatically when the
settings change).

#### Publishing the extension (owner runbook)

The extension manifest carries everything the Marketplaces require (`publisher: rhoella`,
`license: BSD-2-Clause` with `editors/vscode/LICENSE`, `icon.png`, `repository` pointing at
`editors/vscode`, `homepage`, `bugs`); `package-vsix.sh` runs `@vscode/vsce package` without
`--allow-missing-repository`. Each GitHub Release also attaches `rhoella-lang-<version>.vsix`
(universal) and the six bundled `rhoella-lang-<version>-<platform>.vsix` packages built by CI,
which are the artifacts to publish or install directly (`code --install-extension <file>`).
The bundled variants are not Marketplace platform-targeted packages — the universal VSIX is the
Marketplace artifact; the per-platform bundles are for direct installation.

Visual Studio Marketplace (owner, one-time setup):

1. Create the publisher `rhoella` at <https://marketplace.visualstudio.com/manage> (the
   publisher id must equal `publisher` in `editors/vscode/package.json`).
2. Create an Azure DevOps personal access token with **Marketplace → Manage** scope.
3. Publish:

   ```sh
   npx @vscode/vsce@4.1.1 publish --packagePath dist/rhoella-lang-<version>.vsix --pat "$VSCE_PAT"
   ```

Open VSX (owner, one-time setup):

1. Sign in at <https://open-vsx.org> and create the namespace (`npx ovsx create-namespace rhoella`).
2. Create an access token and publish:

   ```sh
   npx ovsx publish dist/rhoella-lang-<version>.vsix -p "$OVSX_TOKEN"
   ```

Both commands take the VSIX CI builds for a release (`gh release download v<version>
--pattern 'rhoella-lang-*.vsix'`); bump the version by tagging a release — the VSIX is stamped
with the release version by `package-vsix.sh`.

### Neovim

```lua
vim.lsp.config('rhoella', {
  cmd = { 'rhoella-lsp', '--stdio' },
  filetypes = { 'fluent', 'mf2' },
  root_markers = { '.git' },
})
vim.lsp.enable('rhoella')
```

### Helix

```toml
[language-server.rhoella-lsp]
command = "rhoella-lsp"
args = ["--stdio"]

[[language]]
name = "fluent"
scope = "source.fluent"
file-types = ["ftl"]
language-servers = ["rhoella-lsp"]

[[language]]
name = "mf2"
scope = "source.mf2"
file-types = ["mf2"]
language-servers = ["rhoella-lsp"]
```

## Tree-sitter grammars

`editors/tree-sitter/tree-sitter-fluent` and `editors/tree-sitter/tree-sitter-mf2` are
standalone tree-sitter grammars (`grammar.js`, the generated `src/parser.c` and friends,
`queries/highlights.scm`, `test/corpus/*.txt`, `tree-sitter.json`). Their capture names and
node names follow the Semalume Fluent and MF2 scope bindings (`languages/fluent/fluent.smls`,
`languages/mf2/mf2.smls` in semalume/grammars).

Fluent: messages, terms, attributes (including attributes whose value starts on the next line),
continuations, comments at the three `#` levels, placeables, nested placeables, select
expressions with named, numeric and default (`*`) variant keys, message/term/attribute
references, function and term calls with positional and named arguments, string literals with
escapes, integer and float literals. Continuations and block placeables that follow blank
lines, and legacy syntax, are not covered.

MF2: simple and quoted messages, `.input` / `.local` declarations, `.match` with selectors and
variants (`*` catchall, quoted and unquoted keys), expressions with operands, functions,
options and `@attributes`, quoted and unquoted literals, variables, markup (`{#name}`,
`{/name}`, `{#name/}`), and escapes. Bidi control characters and non-ASCII identifiers (which
the engine accepts) are not covered.

Regenerate and test (the same commands run in CI):

```sh
npx --yes tree-sitter-cli@0.27.3 generate editors/tree-sitter/tree-sitter-fluent
npx --yes tree-sitter-cli@0.27.3 generate editors/tree-sitter/tree-sitter-mf2
npx --yes tree-sitter-cli@0.27.3 test -p editors/tree-sitter/tree-sitter-fluent
npx --yes tree-sitter-cli@0.27.3 test -p editors/tree-sitter/tree-sitter-mf2
```

## Tests

`tests/lsp.rs` drives the server:

- `the_binary_speaks_lsp_over_stdio` spawns the real `rhoella-lsp` binary over pipes and runs
  initialize → didOpen with errors → publishDiagnostics → hover → definition → references →
  prepareRename/rename → documentSymbol → codeAction → formatting → completion → signatureHelp →
  semanticTokens/full → workspace/symbol → full and incremental didChange → didClose →
  shutdown → exit.
- In-process tests drive `rhoella::lsp::Server::handle` for the lifecycle errors, hover
  markdown, cross-file definition/references/rename through a workspace root on disk, variable
  rename, code actions, the outline, formatting, the optional reference check, MF2 diagnostics,
  completion (references, sigils, attributes, function options), signature help (active
  parameter and named options), semantic tokens (FTL and MF2), workspace symbols (open and disk
  files), and the MF2 outline, variable rename and semantic tokens.
- `the_server_agrees_with_the_cst_and_the_formatter_over_the_corpus` opens all 168 files of
  the vendored FTL corpus and checks the published parser diagnostics against
  `rhoella::cst::diagnostics` (448 records), the outline against `rhoella::cst::parse`, the
  formatting edits against `rhoella::fmt::format_source` (77 formattable files), the semantic
  tokens (5-tuples, sorted, non-overlapping, on one line), and a hover on every definition.
