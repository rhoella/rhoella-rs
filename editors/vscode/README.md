# Rhoella FTL & MF2

Fluent (FTL) and MessageFormat 2 (MF2) language support for Visual Studio Code, backed by the
Rhoella language server (`rhoella-lsp`, from the `rhoella` Rust crate — rhoella/rhoella-rs#443).

## Features

- **Syntax highlighting** (TextMate grammars generated from the Semalume Fluent and MF2 scope
  bindings), bracket pairs, auto-closing, comment toggling (`#` in FTL), folding regions
  (`#region` / `#endregion` and indentation) and indentation rules.
- **Diagnostics** as you type: the FTL parser's errors with ranges (narrowed to the offending id
  or attribute), duplicate ids, MF2 syntax and data-model errors, and optionally the
  undefined-reference checks of `rhoella validate` (`rhoella.lsp.checkReferences`).
- **Hover**: the definition's signature and the `#` documentation comment directly above it;
  variables and functions get their own summary.
- **Go to definition** from `{ message }`, `{ message.attr }`, `{ -term }`, `{ -term.attr }` to
  the defining id (or attribute name), across the open documents and the workspace's `.ftl` files.
- **Find references** and **rename** (F2) of message and term ids — the definition and every
  reference, across the workspace — and of `$variables` within the resource.
- **Document outline**: messages, terms and their attributes.
- **Quick fixes**: insert the missing `-` term sigil (a `{ name }` that only a term `-name`
  defines, and the reverse), and comment out a junk line.
- **Formatting**: Format Document runs `rhoella fmt` (the canonical, semantics-preserving
  formatter) on the whole FTL resource.

## Requirements

The `rhoella-lsp` binary:

```sh
cargo install rhoella        # installs `rhoella` and `rhoella-lsp`
```

or download the release archive for your platform from the
[rhoella-rs releases](https://github.com/rhoella/rhoella-rs/releases) and put `rhoella-lsp` on
your `PATH`. A packaged VSIX may carry a platform binary under `bin/<platform>-<arch>/`.

Settings:

| Setting | Default | Meaning |
|---|---|---|
| `rhoella.lsp.path` | `""` | Path to `rhoella-lsp`. Empty: bundled binary if present, else `PATH`. |
| `rhoella.lsp.checkReferences` | `false` | Report undefined message/term/attribute references across the workspace as warnings. |

Commands: **Rhoella: Restart Language Server**.

## Languages

| Language | Id | Extensions |
|---|---|---|
| Fluent | `fluent` | `.ftl` |
| MessageFormat 2 | `mf2` | `.mf2` |

MF2 documents get diagnostics from the rhoella MF2 parser (syntax and data-model errors) and
syntax highlighting; FTL documents get the full feature set. See `docs/lsp.md` in the
rhoella-rs repository for the complete protocol surface.

## Publishing (maintainers)

The extension ships two ways: as `rhoella-lang-<version>.vsix` attached to each
[rhoella-rs release](https://github.com/rhoella/rhoella-rs/releases) (built in CI by
`package-vsix.sh`), and — once the owner has created the publisher and tokens — on the Visual
Studio Marketplace and Open VSX. The manifest carries the fields both registries require
(`publisher: rhoella`, `license` + `LICENSE`, `icon.png`, `repository`, `homepage`, `bugs`).

```sh
# Visual Studio Marketplace (publisher `rhoella` at marketplace.visualstudio.com/manage,
# Azure DevOps PAT with Marketplace → Manage scope)
npx @vscode/vsce@4.1.1 publish --packagePath dist/rhoella-lang-<version>.vsix --pat "$VSCE_PAT"

# Open VSX (namespace `rhoella`: npx ovsx create-namespace rhoella)
npx ovsx publish dist/rhoella-lang-<version>.vsix -p "$OVSX_TOKEN"
```

See `docs/lsp.md` ("Publishing the extension") for the full runbook.
