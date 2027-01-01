# Security policy

This repository ships the `rhoella` Rust crate (the rhoella core, the
`rhoella` CLI, the `rhoella-lsp` language server and the `rhoella-mcp`
MCP server) and the editor extensions under `editors/`.

## Supported versions

Security fixes are released as patch versions of the current release
line (currently `0.3.x`). Use the latest published version from
crates.io.

| Version | Supported |
| ------- | --------- |
| latest `0.3.x` | yes |
| older releases | no — please upgrade |

## Reporting a vulnerability

Please report security issues **privately** through GitHub's private
vulnerability reporting:

<https://github.com/rhoella/rhoella-rs/security/advisories/new>

Do not open a public issue, discussion or pull request for a suspected
vulnerability. Include what you can of:

- the affected crate, binary or editor extension and its version,
- a reproduction (input, script or test case),
- the impact you believe it has,
- any suggested fix.

We aim to acknowledge a report within a week, confirm the impact, and
coordinate disclosure and a patched release with you.

## Supply chain

- **Build provenance (SLSA)**: the `.crate` published to crates.io and
  the CycloneDX SBOM are attested with
  `actions/attest-build-provenance` in `.github/workflows/release.yml`;
  the per-platform release archives, the VS Code extension (`.vsix`),
  the installer scripts (`install.sh`, `install.ps1`) and the combined
  `SHA256SUMS` are attested in
  `.github/workflows/cli-binaries.yml`. Verify a downloaded file with:

      gh attestation verify rhoella-<version>.crate --repo rhoella/rhoella-rs
      gh attestation verify rhoella-<version>-<target>.tar.gz --repo rhoella/rhoella-rs

- **Trusted Publishing (OIDC)**: crates.io releases use
  `rust-lang/crates-io-auth-action` — no long-lived publish token is
  stored in the repository.
- **SBOM**: a CycloneDX SBOM (`rhoella.cdx.json`) is generated from the
  published dependency graph and attached to every GitHub Release.
- **Gates**: CI runs `cargo deny check` (advisories, licenses, bans,
  sources), `cargo fuzz` targets (ASan and TSan smoke), Miri over the
  pure core subset, mutation testing of the pinned module set and the
  oracle/behavior suites; see [README](README.md#assurance-gates).
- **Scorecard**: `.github/workflows/scorecard.yml` runs OpenSSF
  Scorecard weekly and publishes the result to the Scorecard API.
- **Data**: the optional `rhoella-cldr` data package is
  checksum-verified (SHA-256 against its sealed manifest) on every
  read; the core has no network access and binds no sockets — the
  `rhoella-lsp` and `rhoella-mcp` servers speak over stdio only.
