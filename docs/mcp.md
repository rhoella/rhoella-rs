# Agent tooling: the `rhoella-mcp` Model Context Protocol server

`rhoella-mcp` is the Rhoella Model Context Protocol (MCP) server over the Rust core
(rhoella/rhoella-rs#144). It exposes the engine's localization tools to agents and MCP-capable
editors — lint, validate, format and extract Fluent (FTL) resources; qa a translation catalog
against its source and diff two catalog versions; segment text (UAX #29 / UAX #14); collate
strings (UCA with CLDR tailorings); transliterate (CLDR transforms); convert units; verify and
describe the sealed CLDR data package — over JSON-RPC 2.0 on stdin/stdout,
with only `std` and `serde_json`: no runtime, no TLS, no network.

## Installing

```sh
cargo install rhoella          # installs `rhoella`, `rhoella-lsp` and `rhoella-mcp`
```

Release archives (`rhoella-<version>-<target>.tar.gz` from the
[rhoella-rs releases](https://github.com/rhoella/rhoella-rs/releases)) carry all three binaries;
put the directory on `PATH`.

```sh
rhoella-mcp --help
rhoella-mcp --version
```

`--cldr PATH` points the CLDR loader at a sealed rhoella-cldr package at startup (otherwise
`RHOELLA_CLDR_DATA` or the installed package resolves it). The tools that read CLDR data
(`rhoella_segment`, `rhoella_collate`, `rhoella_transliterate`, `rhoella_convert_unit`,
`rhoella_validate` with `locale`, `rhoella_qa` with `targetLocale`, `rhoella_conformance`)
fail loudly with the `CldrError`
message when no package is available.

## Transport and protocol revisions

MCP's **stdio transport**: newline-delimited JSON-RPC 2.0 — one JSON message per line in each
direction, no embedded newlines. The server answers each request whole and keeps no session
state; it implements **tools only** (`tools/list`, `tools/call`, and `server/discover`).

Both protocol revisions in circulation are served:

| revision | shape |
|---|---|
| **2026-07-28** (stateless) | No `initialize` handshake. Every request carries its protocol version in `params._meta["io.modelcontextprotocol/protocolVersion"]` (and `io.modelcontextprotocol/clientCapabilities`; `io.modelcontextprotocol/clientInfo` is accepted). Results carry `resultType: "complete"` and `_meta["io.modelcontextprotocol/serverInfo"]` (`{"name": "rhoella-mcp", "version": …}`). `tools/list` and `server/discover` are cacheable: `ttlMs: 3600000`, `cacheScope: "public"`. An unsupported version is JSON-RPC error `-32022` with `data: {"supported": [...], "requested": ...}`. `initialize` and `ping` were removed and answer `-32601`. |
| **2025-11-25** and earlier (`2025-06-18`, `2025-03-26`, `2024-11-05`) | The classic handshake: `initialize` (request `protocolVersion`; a known version is echoed, an unknown one receives our latest classic version `2025-11-25`) → `notifications/initialized` → requests. Classic result shapes (no `resultType`, no `ttlMs`). `ping` → `{}`. The tools answer without any handshake as well — the server holds no per-connection state. |

`server/discover` is answered in the modern result shape in every case (clients may call it
before any other request, including as a backward-compatibility probe on stdio). Its
`supportedVersions` is `["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26",
"2024-11-05"]`; a request that carries one of the classic versions inline in `_meta` receives
the classic result shape.

Not implemented (documented limits): resources, prompts, `subscriptions/listen`, the tasks
extension, multi-round-trip requests, sampling and log notifications. `tools/list` is a
single page (no cursor), and its order is deterministic.

### JSON-RPC error codes

| code | when |
|---:|---|
| `-32700` | a line that is not JSON (`id: null`; the session continues) |
| `-32600` | a message that is not an object, or a request without `method` |
| `-32601` | an unknown method (also `initialize`/`ping` with an inline 2026-07-28 version) |
| `-32602` | invalid params: `initialize` without `protocolVersion`, `tools/call` without `name`, or an **unknown tool name** (`Unknown tool: …`) |
| `-32022` | an inline protocol version the server does not support (`data.supported`, `data.requested`) |

Errors **inside** a tool call are not protocol errors: per the MCP specification a `tools/call`
result carries `isError: true` with the message in its `content` text — invalid arguments
(`Invalid arguments for tool <name>: Missing required property '…'`) and execution errors
(unreadable file, `CldrError`, `UnknownTransformError`, `IncompatibleUnitsError`, …). The
message text of the latter is the engine error's `Display` form.

## Tools

Every tool returns one `content` item of type `text` holding pretty-printed JSON. No tool
modifies the filesystem: `rhoella_format` returns the formatted text, it does not write it.

| tool | arguments | result (JSON text) |
|---|---|---|
| `rhoella_lint` | `source` or `path` | `{clean, errorCount, diagnostics: [{file, type, message, line, column, span}]}` — mirrors `rhoella lint` |
| `rhoella_validate` | `source` or `path`, or `sources: [{source|path}]`; optional `locale`, `cldrPath` | `{clean, files, messages, errorCount, errors: ["file: detail", …]}` — mirrors `rhoella validate`: parser diagnostics, duplicate ids, undefined message/term/attribute references, NUMBER-select keys against the CLDR cardinal categories of `locale` (with the sealed package at `cldrPath`, which also becomes the server's data directory) |
| `rhoella_format` | `source` or `path` | `{ok: true, changed, formatted}` or, on parse errors, `ok: false, diagnostics: […]` with `isError: true` — mirrors `rhoella fmt` (never writes) |
| `rhoella_extract` | `source` or `path`, or `sources: [{source|path}]` | `{files: [{path, messages: [{id, attributes, variables, references}]}], messageCount, errorCount, diagnostics}` — the `rhoella extract` catalog plus diagnostics |
| `rhoella_segment` | `text` (required); `kind`: `grapheme` (default) / `word` / `sentence` / `line` (aliases `graphemes`, `grapheme_cluster(s)`, `words`, `sentences`, `lines` accepted); optional `locale` | `{kind, locale, offsetUnit: "code_point", boundaries: [offsets], segments: [strings]}` — UAX #29 boundaries over the sealed CLDR rules and UCD 18.0.0 property tables; UAX #14 line-break opportunities (no 0, ends with the text length); `locale` selects a baked locale override (el, en-US-POSIX, ja, zh, zh-Hant) through the subtag ladder |
| `rhoella_collate` | `locale?`, `options?`, and one of: `a` + `b` (compare) · `strings` (sort) · `key` (sort key) | `{compare: "less"\|"equal"\|"greater", a, b, locale}` · `{sorted: […], count, locale}` · `{sortKey: "<hex>", key, locale}`. `options`: `{strength: primary\|secondary\|tertiary\|quaternary\|identical, case_first: upper\|lower, case_level, numeric, ignore_punctuation}` (the shared `CollationOptions` shape) |
| `rhoella_transliterate` | `text`, `transform` (CLDR transform id or alias, e.g. `Cyrillic-Latin`, `Hiragana-Latin`, `Han-Latin`, `Fullwidth-Halfwidth`) | `{result, transform}`; unknown ids raise `UnknownTransformError`, ids outside the compiled scope `UnsupportedTransformError` |
| `rhoella_convert_unit` | one of: `value` + `from` + `to` (single unit id) · `value` + `from` + `to: [unit ids]` (mixed-unit chain) · `value` + `from` + `locale` (+ `usage`; or `preferred: true`) (the locale's preferred unit) · `unit` alone (its quantity). `value` is decimal text or a JSON number | `{value, from, to}` · `{parts: [{unit, value}], from, to}` · `{unit, parts: [{unit, value}]}` (preferred) · `{unit, quantity}` — exact decimal arithmetic over the sealed unit-conversion factors |
| `rhoella_qa` | `source`, `target` (FTL text); optional `sourceLocale`, `targetLocale` | `{source, target, findings: [{code, entry, attribute, detail, side}], summary: {findings}}` — mirrors `rhoella qa`: parser diagnostics; missing/extra messages and attributes; variable and term drift; identical-to-source (skipped for `-` terms); missing-plural-arm against the CLDR cardinal categories of `targetLocale` (no package: the plural check is skipped). Finding codes: `parse-error`, `missing-message`, `extra-message`, `missing-attribute`, `extra-attribute`, `identical-to-source`, `missing-variable`, `extra-variable`, `missing-term`, `extra-term`, `missing-plural-arm` |
| `rhoella_diff` | `old`, `new` (FTL text) | `{old, new, changes: [{code, entry, attribute, detail}], summary: {changes}}` — mirrors `rhoella diff`: `added`, `removed`, `changed-value`, `added-attribute`, `removed-attribute`, `changed-attribute`, `variable-added`, `variable-removed`, `term-added`, `term-removed`, `arm-added`, `arm-removed` |
| `rhoella_cldr_verify` | `path?` | `{verified: true, path, release, locales: […], localeCount}` — verifies every artifact seal and every baked binary of the sealed package at `path` (which becomes the server's data directory) or of the loaded one; mirrors `rhoella cldr verify` |
| `rhoella_conformance` | none | `{server: {name, version}, engine: {name, language, core, platform}, formats: ["fluent", "messageformat2"], protocolVersions: {modern: […], classic: […]}, tools: […], cldr: {loaded, release?, localeCount?} \| {loaded: false, error}}` |

### Example

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"rhoella_segment","arguments":{"text":"Hello, world!","kind":"word"}}}
```

```json
{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\n  \"kind\": \"word\",\n  \"locale\": null,\n  \"offsetUnit\": \"code_point\",\n  \"boundaries\": [\n    0,\n    5,\n    6,\n    7,\n    12,\n    13\n  ],\n  \"segments\": [\n    \"Hello\",\n    \",\",\n    \" \",\n    \"world\",\n    \"!\"\n  ]\n}"}],"isError":false}}
```

## Client configuration

Claude Code:

```sh
claude mcp add rhoella -- rhoella-mcp --cldr /path/to/rhoella-cldr
```

Any MCP client that spawns stdio servers (Claude Desktop, editors, agent frameworks):

```json
{
  "mcpServers": {
    "rhoella": {
      "command": "rhoella-mcp",
      "args": ["--cldr", "/path/to/rhoella-cldr"]
    }
  }
}
```

A 2026-07-28 client starts with `server/discover` and sends the protocol version inline with
every request; a 2025-11-25 client starts with `initialize` and `notifications/initialized`.
The same binary answers both.

## Limits

- Tools only: no resources, prompts, subscriptions, tasks or MRTR; no server-initiated
  requests. No pagination (`tools/list` is one page).
- Read-only: nothing writes files or talks to the network.
- `rhoella_cldr_verify` and `rhoella_validate` with `cldrPath` switch the process's CLDR data
  directory (a `set_data_dir` call), which affects later calls in the same session.
- Source arguments are UTF-8 text; file reads are unbounded (like the CLI).
- The protocol surface, the tool schemas and the error shapes are pinned by `tests/mcp.rs`,
  which drives the real binary over pipes and the server in-process against a sealed CLDR
  package.
