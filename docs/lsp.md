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
`rhoella-lsp`; put the directory on `PATH`. Each release also attaches the VS Code extension as
`rhoella-lang-<version>.vsix` (built by `editors/vscode/package-vsix.sh`).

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

### Document symbols — `textDocument/documentSymbol`

The CST outline: one `DocumentSymbol` per message (`kind: 12`, Function) or term
(`kind: 14`, Constant, `detail: "term"`) with the entry's range and the id as
`selectionRange`; the attributes are children (`kind: 8`, Field) with the attribute's range and
name as `selectionRange`. MF2 documents have no outline (`[]`).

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
source has parse errors (the formatter refuses it) or when the document is MF2. `options` and
range formatting are not used.

### Workspace scope

Definition, references, rename, hover resolution and the reference check see the current
document first, then the other open documents (by URI), then the `.ftl` files under the
workspace root that are not open in the editor (an open file shadows its disk copy). The disk
scan skips dot-directories, `node_modules` and `target`, symlinks, files over 1 MiB, and stops
after 2000 files; it runs per request (no cache).

## Known limits

- No completion, signature help, semantic tokens or workspace symbols.
- Only the first workspace folder is used (`workspaceFolders[0]`, else `rootUri`, else
  `rootPath`).
- A document's changes are analysed on every `didChange` (the CST parse of one resource).
- MF2 diagnostics cover the document (the MF2 error type has no offsets); MF2 has no outline,
  formatting, definition or rename.
- Rename is limited to message/term ids and `$variables`; attributes, functions and named
  arguments are not renameable. References to a variable in other resources are not tied
  together.
- Windows named pipes are not opened directly: clients use the child process's stdio pipes,
  which is what VS Code and the other LSP clients do on Windows.

## Editors

### VS Code (and VS Code forks)

The extension is in `editors/vscode`:

```sh
cd editors/vscode
npm ci
bash package-vsix.sh                 # dist/rhoella-lang-<version>.vsix
code --install-extension dist/rhoella-lang-<version>.vsix
```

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
built by CI, which is the artifact to publish.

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
  prepareRename/rename → documentSymbol → codeAction → formatting → full and incremental
  didChange → didClose → shutdown → exit.
- In-process tests drive `rhoella::lsp::Server::handle` for the lifecycle errors, hover
  markdown, cross-file definition/references/rename through a workspace root on disk, variable
  rename, code actions, the outline, formatting, the optional reference check and MF2
  diagnostics.
- `the_server_agrees_with_the_cst_and_the_formatter_over_the_corpus` opens all 168 files of
  the vendored FTL corpus and checks the published parser diagnostics against
  `rhoella::cst::diagnostics` (448 records), the outline against `rhoella::cst::parse`, the
  formatting edits against `rhoella::fmt::format_source` (77 formattable files), and a hover on
  every definition.
